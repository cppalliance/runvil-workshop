//! Builds Workshop or its Tauri bundle for one platform. All five first-party
//! Plugins (bashkit, mcp, std, terminal, and web) are statically linked into
//! Workshop.
//!
//! ## Invariants
//!
//! - Tier: build tooling; orchestrates Cargo and the Tauri CLI as child
//!   processes without depending on `workshop` or `workshop-*` crates at the
//!   Rust library level. `cargo test -p build-xtask` enforces the tier
//!   and product boundaries.
//! - All five first-party Plugins link statically into Workshop, so neither
//!   build mode copies or bundles separate dynamic libraries.

use std::ffi::OsString;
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
#[path = "main/runner.rs"]
mod runner;

use args::{Request, parse_arguments};
use bundle::build_bundle;
use pipeline::build_workshop;
use runner::install_cancel_handler;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Profile {
    Debug,
    Release,
}

#[derive(Debug, Eq, PartialEq)]
struct BuildRequest {
    profile: Profile,
    target: Option<String>,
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
}

/// `tests/cancellation.rs` runs the build in a temporary workspace.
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
            .join("ui")
            .join("node_modules")
            .join("@tauri-apps")
            .join("cli")
            .join("tauri.js");
        let signing_key =
            std::env::var_os("TAURI_SIGNING_PRIVATE_KEY").filter(|key| !key.is_empty());
        Ok(Self {
            workspace_root,
            target_root,
            cargo,
            node: PathBuf::from("node"),
            tauri_cli,
            signing_key,
        })
    }

    /// Every child that runs Cargo gets the absolute root this process reads
    /// its outputs from. Cargo resolves a relative `CARGO_TARGET_DIR` against
    /// its own working directory, which differs between children (the Tauri
    /// CLI runs from `crates/workshop`), and `CARGO_TARGET_DIR`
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
    build: impl FnOnce(&mut ProcessRunner) -> Result<(), String>,
) -> Result<(), String> {
    let cancel = install_cancel_handler().map_err(|error| error.to_string())?;
    build(&mut ProcessRunner::new(cancel))
}

#[cfg(test)]
#[path = "main/tests.rs"]
mod tests;
