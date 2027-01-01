//! `cargo workshop bundle`: builds Workshop for one target in release.
//! On Windows it compiles the plain `rv-workshop.exe` release binary with
//! Cargo and stages it in `<triple>/release/bundle/windows`; on macOS and
//! Linux it bundles `Runvil Workshop.app` or the AppImage with the pinned
//! Tauri CLI under `<triple>/release/bundle/<macos|appimage>`. The Runvil
//! Suite installers are built from this bundle in `cppalliance/runvil`.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;

use super::args::BundleRequest;
use super::pipeline::{resolve_target, run_checked};
use super::{BuildEnvironment, CommandRunner, CommandSpec, OutputMode};

/// Check Node before clearing any previous Tauri bundle.
const NODE_CHECK: &str = "`node --version` (the Tauri CLI runs on `node` from PATH)";
const WINDOWS_BINARY_NAME: &str = "rv-workshop.exe";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum System {
    Windows,
    MacOs,
    Linux,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Platform {
    pub(super) system: System,
}

impl Platform {
    pub(super) fn from_triple(target: &str) -> Result<Self, String> {
        let parts: Vec<&str> = target.split('-').collect();
        let supported_arch = matches!(parts.first(), Some(&("x86_64" | "aarch64")));
        let system = match parts.get(1..) {
            Some(["pc", "windows", "msvc"]) => Some(System::Windows),
            Some(["apple", "darwin"]) => Some(System::MacOs),
            Some(["unknown", "linux", "gnu"]) => Some(System::Linux),
            _ => None,
        };
        match system {
            Some(system) if supported_arch => Ok(Self { system }),
            _ => Err(format!(
                "bundle target `{target}` is not supported; supported: x86_64 or aarch64 \
                 with pc-windows-msvc, apple-darwin, or unknown-linux-gnu"
            )),
        }
    }

    /// The Tauri bundle format for macOS and Linux, or `None` on Windows
    /// where `bundle` builds the plain `rv-workshop.exe` release binary.
    pub(super) fn tauri_bundle(self) -> Option<&'static str> {
        match self.system {
            System::Windows => None,
            System::MacOs => Some("app"),
            System::Linux => Some("appimage"),
        }
    }

    fn bundle_directory(self) -> &'static str {
        match self.system {
            System::Windows => "windows",
            System::MacOs => "macos",
            System::Linux => "appimage",
        }
    }
}

pub(super) fn build_bundle(
    request: &BundleRequest,
    environment: &BuildEnvironment,
    runner: &mut impl CommandRunner,
) -> Result<(), String> {
    let target = resolve_target(request.target.as_deref(), environment, runner)?;
    let platform = Platform::from_triple(&target)?;
    let release = environment.target_root.join(&target).join("release");
    let bundle_directory = release.join("bundle").join(platform.bundle_directory());
    if let Some(format) = platform.tauri_bundle() {
        preflight_tauri(environment)?;
        run_checked(runner, &node_check_command(environment), NODE_CHECK)?;
        // A bundle left by an earlier build, possibly at another version, must
        // not sit beside this build's in the directory this mode prints.
        remove_directory(&bundle_directory)?;
        let bundle = tauri_build_command(environment, &target, format);
        run_checked(runner, &bundle, "Workshop bundle")?;
    } else {
        let build = windows_release_command(environment, &target);
        run_checked(runner, &build, "Workshop bundle")?;
        stage_windows_binary(&release, &bundle_directory)?;
    }
    println!("bundle: {}", bundle_directory.display());
    Ok(())
}

fn preflight_tauri(environment: &BuildEnvironment) -> Result<(), String> {
    if !environment.tauri_cli.is_file() {
        return Err(format!(
            "the Tauri CLI is missing at {}; run `npm ci --prefix ui` first",
            environment.tauri_cli.display()
        ));
    }
    Ok(())
}

/// The Cargo release build of `rv-workshop.exe` for Windows.
fn windows_release_command(environment: &BuildEnvironment, target: &str) -> CommandSpec {
    CommandSpec {
        program: environment.cargo.clone(),
        args: [
            "build",
            "--locked",
            "--release",
            "-p",
            "workshop",
            "--target",
            target,
        ]
        .map(OsString::from)
        .to_vec(),
        current_dir: environment.workspace_root.clone(),
        envs: environment.cargo_envs(),
        output_mode: OutputMode::Inherit,
    }
}

/// Stages the freshly built `rv-workshop.exe` into a clean bundle directory
/// so stale outputs from earlier builds never linger beside it.
fn stage_windows_binary(release: &Path, bundle_directory: &Path) -> Result<(), String> {
    let source = release.join(WINDOWS_BINARY_NAME);
    if !source.is_file() {
        return Err(format!(
            "Workshop build did not produce {}",
            source.display()
        ));
    }
    remove_directory(bundle_directory)?;
    fs::create_dir_all(bundle_directory)
        .map_err(|error| format!("cannot create {}: {error}", bundle_directory.display()))?;
    let destination = bundle_directory.join(WINDOWS_BINARY_NAME);
    fs::copy(&source, &destination).map_err(|error| {
        format!(
            "cannot copy {} to {}: {error}",
            source.display(),
            destination.display()
        )
    })?;
    Ok(())
}

/// The Tauri build of Workshop's bundle for macOS or Linux.
fn tauri_build_command(environment: &BuildEnvironment, target: &str, format: &str) -> CommandSpec {
    let mut args = vec![environment.tauri_cli.clone().into_os_string()];
    args.extend(["build", "--ci", "--target", target, "--bundles", format].map(OsString::from));
    CommandSpec {
        program: environment.node.clone(),
        args,
        current_dir: environment.workspace_root.join("crates").join("workshop"),
        envs: environment.cargo_envs(),
        output_mode: OutputMode::Inherit,
    }
}

fn node_check_command(environment: &BuildEnvironment) -> CommandSpec {
    CommandSpec {
        program: environment.node.clone(),
        args: vec![OsString::from("--version")],
        current_dir: environment.workspace_root.clone(),
        envs: Vec::new(),
        output_mode: OutputMode::Capture,
    }
}

fn remove_directory(path: &Path) -> Result<(), String> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("cannot clear {}: {error}", path.display())),
    }
}
