//! Builds Workshop, or its Tauri bundle for one platform, with the pinned
//! Gateway release. For Windows targets the Gateway is Tauri's sidecar
//! inside Workshop's bundle; macOS and Linux install it beside Workshop,
//! so their bundles do not hold it. The Gateway is its own product in
//! `cppalliance/runvil-gateway`, so nothing here compiles it. Every build
//! and every bundle holds the libraries of the std Plugin, the bashkit
//! Plugin, and the web Plugin in Workshop's Plugin directory: `plugins`
//! beside Workshop in a build and on Windows, and inside Workshop's
//! bundle on macOS and Linux (`plugin`). The installers are built from
//! the bundle in `cppalliance/runvil`.

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

#[path = "main/args.rs"]
mod args;
#[path = "main/bundle.rs"]
mod bundle;
#[path = "main/pipeline.rs"]
mod pipeline;
#[path = "main/plugin.rs"]
mod plugin;
#[path = "main/runner.rs"]
mod runner;
#[path = "main/sidecar.rs"]
mod sidecar;

use args::{Request, parse_arguments};
use bundle::build_bundle;
use pipeline::build_workshop;
use runner::install_cancel_handler;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Profile {
    Debug,
    Release,
}

impl Profile {
    fn directory(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Release => "release",
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
struct BuildRequest {
    profile: Profile,
    target: Option<String>,
    gateway_binary: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OutputMode {
    Capture,
    Inherit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CommandSpec {
    program: PathBuf,
    args: Vec<OsString>,
    current_dir: PathBuf,
    envs: Vec<(OsString, OsString)>,
    output_mode: OutputMode,
}

#[derive(Debug, Eq, PartialEq)]
struct CommandResult {
    success: bool,
    stdout: String,
    stderr: String,
}

trait CommandRunner {
    /// Refuses to start once a cancel has been requested.
    fn run(&mut self, command: &CommandSpec) -> io::Result<CommandResult>;

    fn cancel_observed(&self) -> bool;
}

#[derive(Debug)]
struct ProcessRunner {
    cancel: CancelController,
}

#[derive(Clone, Debug)]
struct CancelController {
    state: Arc<CancelState>,
}

#[derive(Debug)]
struct CancelState {
    generation: AtomicUsize,
    active_child: Mutex<Option<Child>>,
    termination_error: Mutex<Option<String>>,
}

#[derive(Debug)]
struct BuildEnvironment {
    workspace_root: PathBuf,
    /// The absolute target folder, as `cargo metadata` reports it, so it
    /// follows `CARGO_TARGET_DIR`, `CARGO_BUILD_TARGET_DIR`, and
    /// `build.target-dir` in a Cargo configuration alike.
    target_root: PathBuf,
    cargo: PathBuf,
    node: PathBuf,
    tauri_cli: PathBuf,
    signing_key: Option<OsString>,
    /// The Gateway binary `RUNVIL_GATEWAY_SIDECAR` names, when set.
    gateway_sidecar: Option<PathBuf>,
}

/// The environment variable naming the workspace root in place of the
/// checkout this crate was compiled in. `tests/cancellation.rs` sets it so
/// the subprocess stages its Gateway in a temporary tree: a test that
/// staged in the checkout's sidecar slot and was killed left its fake
/// Gateway there, and every later build shipped it.
const WORKSPACE_ROOT_VARIABLE: &str = "BUILD_WORKSHOP_ROOT";

impl BuildEnvironment {
    fn discover() -> Result<Self, anyhow::Error> {
        let workspace_root = match std::env::var_os(WORKSPACE_ROOT_VARIABLE) {
            Some(value) if value.is_empty() => {
                return Err(anyhow::anyhow!(
                    "{WORKSPACE_ROOT_VARIABLE} must not be empty"
                ));
            }
            Some(value) => PathBuf::from(value),
            None => {
                let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
                manifest_dir
                    .parent()
                    .and_then(|crates| crates.parent())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "cannot derive the workspace root from {}",
                            manifest_dir.display()
                        )
                    })?
                    .to_path_buf()
            }
        };
        let cargo = std::env::var_os("CARGO")
            .or_else(|| option_env!("CARGO").map(OsString::from))
            .map(PathBuf::from)
            .ok_or_else(|| {
                anyhow::anyhow!("Cargo did not provide the executable used for this command")
            })?;
        if std::env::var_os("CARGO_TARGET_DIR").is_some_and(|value| value.is_empty()) {
            return Err(anyhow::anyhow!("CARGO_TARGET_DIR must not be empty"));
        }
        let target_root = cargo_target_directory(&cargo, &workspace_root)?;
        let tauri_cli = workspace_root
            .join("crates")
            .join("workshop")
            .join("node_modules")
            .join("@tauri-apps")
            .join("cli")
            .join("tauri.js");
        let signing_key =
            std::env::var_os("TAURI_SIGNING_PRIVATE_KEY").filter(|key| !key.is_empty());
        let gateway_sidecar = match std::env::var_os(sidecar::GATEWAY_SIDECAR_VARIABLE) {
            Some(value) if value.is_empty() => {
                return Err(anyhow::anyhow!(
                    "{} must not be empty",
                    sidecar::GATEWAY_SIDECAR_VARIABLE
                ));
            }
            Some(value) => Some(PathBuf::from(value)),
            None => None,
        };
        Ok(Self {
            workspace_root,
            target_root,
            cargo,
            node: PathBuf::from("node"),
            tauri_cli,
            signing_key,
            gateway_sidecar,
        })
    }

    /// Every child that runs Cargo gets the absolute root this process reads
    /// its outputs from. Cargo resolves a relative `CARGO_TARGET_DIR` against
    /// its own working directory, which differs between children (the Tauri
    /// CLI runs from `crates/workshop/desktop`), and `CARGO_TARGET_DIR`
    /// outranks a folder a Cargo configuration names, so each child builds
    /// where this process looks.
    fn cargo_envs(&self) -> Vec<(OsString, OsString)> {
        vec![(
            OsString::from("CARGO_TARGET_DIR"),
            self.target_root.clone().into_os_string(),
        )]
    }
}

/// The command that asks Cargo for the workspace's target folder. It runs
/// in this process's working directory, as the `cargo workshop` that
/// started it did, so Cargo reads the same configuration files and resolves
/// a relative `CARGO_TARGET_DIR` against the same folder.
fn target_directory_command(cargo: &Path, workspace_root: &Path) -> Command {
    let mut command = Command::new(cargo);
    command
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(workspace_root.join("Cargo.toml"))
        .stdin(Stdio::null())
        .stderr(Stdio::inherit());
    command
}

/// The `target_directory` of the output of `cargo metadata`.
fn target_directory(metadata: &[u8]) -> Result<PathBuf, String> {
    let metadata: serde_json::Value = serde_json::from_slice(metadata)
        .map_err(|error| format!("`cargo metadata` did not print JSON: {error}"))?;
    metadata
        .get("target_directory")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| "`cargo metadata` printed no `target_directory`".to_owned())
}

/// The absolute target folder Cargo builds the workspace into.
fn cargo_target_directory(cargo: &Path, workspace_root: &Path) -> Result<PathBuf, anyhow::Error> {
    let output = target_directory_command(cargo, workspace_root)
        .output()
        .map_err(|error| anyhow::anyhow!("cannot run `cargo metadata`: {error}"))?;
    if !output.status.success() {
        return Err(anyhow::anyhow!(
            "`cargo metadata` failed with {}, so the target folder is unknown",
            output.status
        ));
    }
    target_directory(&output.stdout).map_err(anyhow::Error::msg)
}

#[derive(Debug, Eq, PartialEq)]
struct BuildError {
    primary: String,
    cleanup: Option<String>,
}

#[derive(Debug, Eq, PartialEq)]
struct StepError {
    message: String,
    canceled: bool,
}

impl StepError {
    fn failed(message: String) -> Self {
        Self {
            message,
            canceled: false,
        }
    }
}

impl From<StepError> for BuildError {
    fn from(error: StepError) -> Self {
        Self {
            primary: error.message,
            cleanup: None,
        }
    }
}

impl fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.primary)?;
        if let Some(cleanup) = &self.cleanup {
            write!(formatter, "\ncleanup also failed: {cleanup}")?;
        }
        Ok(())
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args
        .iter()
        .any(|argument| argument == "-h" || argument == "--help")
    {
        print!("{}", args::USAGE);
        return ExitCode::SUCCESS;
    }
    let request = match parse_arguments(&args) {
        Ok(request) => request,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let environment = match BuildEnvironment::discover() {
        Ok(environment) => environment,
        Err(error) => {
            eprintln!("build-workshop failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = match &request {
        Request::Build(request) => {
            with_process_runner(|runner| build_workshop(request, &environment, runner))
        }
        Request::Bundle(request) => {
            with_process_runner(|runner| build_bundle(request, &environment, runner))
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("build-workshop failed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn with_process_runner(
    build: impl FnOnce(&mut ProcessRunner) -> Result<(), BuildError>,
) -> Result<(), String> {
    let cancel = install_cancel_handler().map_err(|error| error.to_string())?;
    build(&mut ProcessRunner::new(cancel)).map_err(|error| error.to_string())
}

#[cfg(test)]
#[path = "main/tests.rs"]
mod tests;
