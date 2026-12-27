//! Unit tests for the build command sequence, with the fake runner and
//! test workspace every mode's tests share.

use std::collections::VecDeque;
use std::fmt;
use std::path::Path;

use tempfile::TempDir;

use super::*;
use args::BundleRequest;

#[path = "tests/args.rs"]
mod args_tests;
#[path = "tests/bundle.rs"]
mod bundle_tests;
#[path = "tests/config.rs"]
mod config_tests;
#[path = "tests/failures.rs"]
mod failures;
#[path = "tests/plugin.rs"]
mod plugin_tests;

enum FakeResponse {
    Completed(CommandResult),
    CompletedAndCanceled,
    CanceledBeforeStart,
    CanceledAfterStart,
    SpawnFailed(io::ErrorKind, &'static str),
    /// Runs the effect, standing in for what the real child does to the
    /// filesystem, then answers with the inner response.
    Act(Box<dyn FnOnce()>, Box<FakeResponse>),
}

impl fmt::Debug for FakeResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Completed(result) => write!(formatter, "Completed({result:?})"),
            Self::CompletedAndCanceled => formatter.write_str("CompletedAndCanceled"),
            Self::CanceledBeforeStart => formatter.write_str("CanceledBeforeStart"),
            Self::CanceledAfterStart => formatter.write_str("CanceledAfterStart"),
            Self::SpawnFailed(kind, message) => {
                write!(formatter, "SpawnFailed({kind:?}, {message})")
            }
            Self::Act(_, response) => write!(formatter, "Act({response:?})"),
        }
    }
}

#[derive(Debug, Default)]
struct FakeRunner {
    responses: VecDeque<FakeResponse>,
    commands: Vec<CommandSpec>,
    cancel_observed: bool,
}

impl FakeRunner {
    fn with_responses(responses: Vec<FakeResponse>) -> Self {
        Self {
            responses: responses.into(),
            commands: Vec::new(),
            cancel_observed: false,
        }
    }

    fn answer(&mut self, response: FakeResponse) -> io::Result<CommandResult> {
        match response {
            FakeResponse::Completed(result) => Ok(result),
            FakeResponse::CompletedAndCanceled => {
                self.cancel_observed = true;
                Ok(CommandResult {
                    success: true,
                    stdout: String::new(),
                    stderr: String::new(),
                })
            }
            FakeResponse::CanceledBeforeStart | FakeResponse::CanceledAfterStart => {
                self.cancel_observed = true;
                Err(io::Error::new(io::ErrorKind::Interrupted, "canceled"))
            }
            FakeResponse::SpawnFailed(kind, message) => Err(io::Error::new(kind, message)),
            FakeResponse::Act(effect, response) => {
                effect();
                self.answer(*response)
            }
        }
    }
}

impl CommandRunner for FakeRunner {
    fn run(&mut self, command: &CommandSpec) -> io::Result<CommandResult> {
        self.commands.push(command.clone());
        if self.cancel_observed {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "canceled before child start",
            ));
        }
        let response = self.responses.pop_front().expect("unexpected command");
        self.answer(response)
    }

    fn cancel_observed(&self) -> bool {
        self.cancel_observed
    }
}

fn success(stdout: &str) -> FakeResponse {
    FakeResponse::Completed(CommandResult {
        success: true,
        stdout: stdout.to_owned(),
        stderr: String::new(),
    })
}

fn failure(stderr: &str) -> FakeResponse {
    FakeResponse::Completed(CommandResult {
        success: false,
        stdout: String::new(),
        stderr: stderr.to_owned(),
    })
}

fn act(effect: impl FnOnce() + 'static, response: FakeResponse) -> FakeResponse {
    FakeResponse::Act(Box::new(effect), Box::new(response))
}

fn repository_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repository root")
        .to_path_buf()
}

/// What the shipped library `library`, one of [`plugin::LIBRARIES`],
/// holds in a test, as Cargo built it in `profile` for the named
/// `target`, or for the host when no target is named. Each library's and
/// each build's differs, so a test shows which one was placed.
fn plugin_bytes(library: &str, target: Option<&str>, profile: &str) -> Vec<u8> {
    format!(
        "{library} for {} in {profile}",
        target.unwrap_or("the host")
    )
    .into_bytes()
}

fn write_file(path: &Path, contents: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("parent directory");
    std::fs::write(path, contents).expect("write file");
}

struct TestEnvironment {
    _temp: TempDir,
    environment: BuildEnvironment,
}

impl TestEnvironment {
    /// Writes each shipped Plugin's library where Cargo leaves it
    /// whenever it builds Workshop for `target`, in either profile, with
    /// the target named or left to the host. Each of the four builds'
    /// libraries holds its own [`plugin_bytes`].
    fn leave_plugins(&self, target: &str) {
        let root = &self.environment.target_root;
        for (base, named) in [(root.clone(), None), (root.join(target), Some(target))] {
            for profile in ["debug", "release"] {
                let built = plugin::built_libraries(&base.join(profile), target);
                for (library, path) in plugin::LIBRARIES.iter().zip(built) {
                    write_file(&path, &plugin_bytes(library, named, profile));
                }
            }
        }
    }

    /// Removes the library `library`, one of [`plugin::LIBRARIES`], that
    /// [`leave_plugins`](Self::leave_plugins) wrote, as a build that
    /// never compiled it leaves things.
    fn lose_plugin(&self, target: &str, library: &str) {
        let root = &self.environment.target_root;
        for base in [root.clone(), root.join(target)] {
            for profile in ["debug", "release"] {
                let built = plugin::built_libraries(&base.join(profile), target);
                for (name, path) in plugin::LIBRARIES.iter().zip(built) {
                    if *name == library {
                        let _ = std::fs::remove_file(path);
                    }
                }
            }
        }
    }
}

fn environment() -> TestEnvironment {
    let temp = tempfile::tempdir().expect("temporary workspace");
    let workspace_root = temp.path().join("repo");
    let target_root = temp.path().join("cargo-target");
    let tauri_cli = temp.path().join("tauri-cli").join("tauri.js");
    std::fs::create_dir_all(&workspace_root).expect("workspace root");
    write_file(&tauri_cli, b"");
    TestEnvironment {
        _temp: temp,
        environment: BuildEnvironment {
            workspace_root,
            target_root,
            cargo: PathBuf::from("selected-cargo"),
            node: PathBuf::from("selected-node"),
            tauri_cli,
            signing_key: None,
        },
    }
}

fn strings(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

fn command(
    environment: &BuildEnvironment,
    program: &str,
    args: &[&str],
    output_mode: OutputMode,
) -> CommandSpec {
    CommandSpec {
        program: PathBuf::from(program),
        args: strings(args),
        current_dir: environment.workspace_root.clone(),
        envs: Vec::new(),
        output_mode,
    }
}

/// The environment a child that runs Cargo gets: the test target root
/// stands in for an absolute `CARGO_TARGET_DIR`.
fn target_root_env(environment: &BuildEnvironment) -> Vec<(OsString, OsString)> {
    vec![(
        OsString::from("CARGO_TARGET_DIR"),
        environment.target_root.clone().into_os_string(),
    )]
}

/// A Cargo build, which runs with the absolute target root.
fn cargo_build(environment: &BuildEnvironment, args: &[&str]) -> CommandSpec {
    CommandSpec {
        envs: target_root_env(environment),
        ..command(environment, "selected-cargo", args, OutputMode::Inherit)
    }
}

/// Sets the key the release secrets set.
fn set_signing_key(environment: &mut BuildEnvironment) {
    environment.signing_key = Some(OsString::from("dW50cnVzdGVkIGNvbW1lbnQ6"));
}

#[test]
fn default_build_derives_the_target_from_cargo() {
    let test_environment = environment();
    let environment = &test_environment.environment;
    let triple = "x86_64-pc-windows-msvc";
    test_environment.leave_plugins(triple);
    let mut runner = FakeRunner::with_responses(vec![
        success("cargo 1.89.0\nhost: x86_64-pc-windows-msvc\n"),
        success(""),
    ]);

    build_workshop(
        &BuildRequest {
            profile: Profile::Debug,
            target: None,
        },
        environment,
        &mut runner,
    )
    .expect("Workshop build");

    assert_eq!(
        runner.commands,
        vec![
            command(environment, "selected-cargo", &["-vV"], OutputMode::Capture),
            cargo_build(environment, &["build", "-p", "workshop"]),
        ]
    );
}

#[test]
fn explicit_linux_release_target_builds_the_selected_profile() {
    let test_environment = environment();
    let environment = &test_environment.environment;
    let triple = "aarch64-unknown-linux-gnu";
    test_environment.leave_plugins(triple);
    let mut runner = FakeRunner::with_responses(vec![success("")]);

    build_workshop(
        &BuildRequest {
            profile: Profile::Release,
            target: Some(triple.to_owned()),
        },
        environment,
        &mut runner,
    )
    .expect("Workshop build");

    assert_eq!(
        runner.commands,
        vec![cargo_build(
            environment,
            &["build", "-p", "workshop", "--release", "--target", triple]
        )]
    );
}

#[test]
fn the_target_root_is_the_folder_a_cargo_configuration_names() {
    let temp = tempfile::tempdir().expect("temporary workspace");
    let workspace = temp.path().join("workspace");
    write_file(
        &workspace.join("Cargo.toml"),
        b"[package]\nname = \"configured\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(&workspace.join("src").join("lib.rs"), b"");
    write_file(
        &workspace.join(".cargo").join("config.toml"),
        b"[build]\ntarget-dir = \"configured-target\"\n",
    );
    let cargo = PathBuf::from(env!("CARGO"));
    let mut command = super::target_directory_command(&cargo, &workspace);
    // The variables would outrank the configuration this test is about.
    command
        .current_dir(&workspace)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR");

    let output = command.output().expect("run cargo metadata");

    assert!(output.status.success(), "cargo metadata: {output:?}");
    let target_root = super::target_directory(&output.stdout).expect("a target folder");
    assert_eq!(
        std::fs::canonicalize(target_root.parent().expect("a parent")).expect("parent exists"),
        std::fs::canonicalize(&workspace).expect("workspace exists")
    );
    assert_eq!(
        target_root.file_name(),
        Some(std::ffi::OsStr::new("configured-target"))
    );
}

#[test]
fn the_target_root_follows_cargo_build_target_dir() {
    let temp = tempfile::tempdir().expect("temporary workspace");
    let workspace = temp.path().join("workspace");
    let env_target = temp.path().join("env-target");
    write_file(
        &workspace.join("Cargo.toml"),
        b"[package]\nname = \"configured\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(&workspace.join("src").join("lib.rs"), b"");
    let cargo = PathBuf::from(env!("CARGO"));
    let mut command = super::target_directory_command(&cargo, &workspace);
    command
        .current_dir(&workspace)
        .env_remove("CARGO_TARGET_DIR")
        .env("CARGO_BUILD_TARGET_DIR", &env_target);

    let output = command.output().expect("run cargo metadata");

    assert!(output.status.success(), "cargo metadata: {output:?}");
    let target_root = super::target_directory(&output.stdout).expect("a target folder");
    assert_eq!(target_root, env_target);
}

#[test]
fn metadata_without_a_target_folder_is_refused() {
    assert_eq!(
        super::target_directory(b"{}"),
        Err("`cargo metadata` printed no `target_directory`".to_owned())
    );
    assert!(super::target_directory(b"not json").is_err());
}
