//! Builds Workshop or its Tauri bundle for one platform. Workshop loads
//! the std, bashkit, and web Plugins from `plugins` beside the executable
//! in development and on Windows, and inside the macOS or Linux bundle.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::{Child, ExitCode};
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
    target_root: PathBuf,
    /// Whether `CARGO_TARGET_DIR` chose `target_root`; otherwise Cargo's
    /// own configuration does, and children are left to it.
    target_root_from_env: bool,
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
        let configured_target = std::env::var_os("CARGO_TARGET_DIR");
        let target_root_from_env = configured_target.is_some();
        let target_root = match configured_target {
            Some(value) if value.is_empty() => {
                return Err(anyhow::anyhow!("CARGO_TARGET_DIR must not be empty"));
            }
            Some(value) => {
                let path = PathBuf::from(value);
                if path.is_absolute() {
                    path
                } else {
                    std::env::current_dir()
                        .map_err(|error| {
                            anyhow::anyhow!("cannot read the current directory: {error}")
                        })?
                        .join(path)
                }
            }
            None => workspace_root.join("target"),
        };
        let cargo = std::env::var_os("CARGO")
            .or_else(|| option_env!("CARGO").map(OsString::from))
            .map(PathBuf::from)
            .ok_or_else(|| {
                anyhow::anyhow!("Cargo did not provide the executable used for this command")
            })?;
        let tauri_cli = workspace_root
            .join("crates")
            .join("workshop")
            .join("node_modules")
            .join("@tauri-apps")
            .join("cli")
            .join("tauri.js");
        let signing_key =
            std::env::var_os("TAURI_SIGNING_PRIVATE_KEY").filter(|key| !key.is_empty());
        Ok(Self {
            workspace_root,
            target_root,
            target_root_from_env,
            cargo,
            node: PathBuf::from("node"),
            tauri_cli,
            signing_key,
        })
    }

    /// Cargo resolves a relative `CARGO_TARGET_DIR` against its own working
    /// directory, which differs between children (the Tauri CLI runs from
    /// `crates/workshop/desktop`), so every child that runs Cargo gets the
    /// absolute root this process reads its outputs from.
    fn cargo_envs(&self) -> Vec<(OsString, OsString)> {
        if !self.target_root_from_env {
            return Vec::new();
        }
        vec![(
            OsString::from("CARGO_TARGET_DIR"),
            self.target_root.clone().into_os_string(),
        )]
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
    build: impl FnOnce(&mut ProcessRunner) -> Result<(), String>,
) -> Result<(), String> {
    let cancel = install_cancel_handler().map_err(|error| error.to_string())?;
    build(&mut ProcessRunner::new(cancel))
}

#[cfg(test)]
#[path = "main/tests.rs"]
mod tests;
