//! Unit tests for the bundle mode's platform table, its command sequence,
//! and its preflight.

use super::*;
use crate::bundle::{Platform, System};

fn release(environment: &BuildEnvironment, target: &str) -> PathBuf {
    environment.target_root.join(target).join("release")
}

/// The platform's bundle directory named `directory` for `target`, which the
/// bundle mode prints.
fn bundle_directory(environment: &BuildEnvironment, target: &str, directory: &str) -> PathBuf {
    release(environment, target).join("bundle").join(directory)
}

pub(super) fn node_found() -> FakeResponse {
    success("v22.0.0\n")
}

/// A build command that writes `files` into the target tree.
pub(super) fn writes(files: Vec<PathBuf>, response: FakeResponse) -> FakeResponse {
    act(
        move || {
            for file in files {
                write_file(&file, b"bundle");
            }
        },
        response,
    )
}

/// The commands a Tauri bundle build of `target` runs once the target is known:
/// the `node` check and the Tauri CLI build of the bundle format `format`.
fn expected_tauri_commands(
    environment: &BuildEnvironment,
    target: &str,
    format: &str,
) -> Vec<CommandSpec> {
    let tauri = [
        environment.tauri_cli.to_str().expect("UTF-8 CLI"),
        "build",
        "--ci",
        "--target",
        target,
        "--bundles",
        format,
    ];
    vec![
        command(
            environment,
            "selected-node",
            &["--version"],
            OutputMode::Capture,
        ),
        CommandSpec {
            current_dir: environment.workspace_root.join("crates").join("workshop"),
            envs: target_root_env(environment),
            ..command(environment, "selected-node", &tauri, OutputMode::Inherit)
        },
    ]
}

pub(super) fn request(target: &str) -> BundleRequest {
    BundleRequest {
        target: Some(target.to_owned()),
    }
}

#[test]
fn maps_each_supported_triple_to_its_platform() {
    for (target, system) in [
        ("x86_64-pc-windows-msvc", System::Windows),
        ("aarch64-pc-windows-msvc", System::Windows),
        ("aarch64-apple-darwin", System::MacOs),
        ("x86_64-apple-darwin", System::MacOs),
        ("x86_64-unknown-linux-gnu", System::Linux),
        ("aarch64-unknown-linux-gnu", System::Linux),
    ] {
        assert_eq!(
            Platform::from_triple(target),
            Ok(Platform { system }),
            "{target}"
        );
    }
    for target in [
        "x86_64-pc-windows-gnu",
        "x86_64-unknown-linux-musl",
        "i686-pc-windows-msvc",
        "x86_64-unknown-freebsd",
        "x86_64-uwp-windows-msvc",
        "aarch64-apple-ios",
        "x86_64-unknown-linux-gnux32",
    ] {
        let error = Platform::from_triple(target).expect_err(target);
        assert!(error.contains(target), "{error}");
    }
}

#[test]
fn windows_builds_and_stages_plain_release_binary_without_tauri_cli() {
    let test_environment = environment();
    let environment = &test_environment.environment;
    // Windows builds rv-workshop.exe directly via Cargo, so a missing Tauri CLI
    // must not block it.
    std::fs::remove_file(&environment.tauri_cli).expect("remove CLI");
    let target = "x86_64-pc-windows-msvc";
    let binary = release(environment, target).join("rv-workshop.exe");
    let directory = bundle_directory(environment, target, "windows");
    let stale = directory.join("Runvil_0.0.1_x64-setup.exe");
    write_file(&stale, b"stale");
    let mut runner = FakeRunner::with_responses(vec![writes(vec![binary.clone()], success(""))]);

    build_bundle(&request(target), environment, &mut runner).expect("bundle");

    assert_eq!(
        runner.commands,
        vec![cargo_build(
            environment,
            &[
                "build",
                "--locked",
                "--release",
                "-p",
                "workshop",
                "--target",
                target,
            ]
        )]
    );
    let staged = directory.join("rv-workshop.exe");
    assert!(staged.is_file());
    assert_eq!(std::fs::read(&staged).expect("staged binary"), b"bundle");
    assert!(!stale.exists(), "an earlier build's file was left");
    assert_eq!(std::fs::read_dir(&directory).expect("bundle").count(), 1);
}

#[test]
fn windows_fails_when_cargo_produces_no_binary() {
    let test_environment = environment();
    let environment = &test_environment.environment;
    let target = "x86_64-pc-windows-msvc";
    let mut runner = FakeRunner::with_responses(vec![success("")]);

    let error = build_bundle(&request(target), environment, &mut runner)
        .expect_err("missing rv-workshop.exe");

    assert!(error.contains("rv-workshop.exe"), "{error}");
}

#[test]
fn linux_from_the_host_bundles_the_appimage_without_unsigned_config() {
    let test_environment = environment();
    let environment = &test_environment.environment;
    let target = "x86_64-unknown-linux-gnu";
    let directory = bundle_directory(environment, target, "appimage");
    let appimage = directory.join("Runvil-Workshop.AppImage");
    let stale = directory.join("Runvil_0.0.1_amd64.AppImage");
    write_file(&stale, b"stale");
    let mut runner = FakeRunner::with_responses(vec![
        success(&format!("cargo 1.89.0\nhost: {target}\n")),
        node_found(),
        writes(
            vec![
                appimage.clone(),
                directory.join("Runvil Workshop.AppDir").join("AppRun"),
            ],
            success(""),
        ),
    ]);

    build_bundle(&BundleRequest { target: None }, environment, &mut runner).expect("bundle");

    let mut expected = vec![command(
        environment,
        "selected-cargo",
        &["-vV"],
        OutputMode::Capture,
    )];
    expected.extend(expected_tauri_commands(environment, target, "appimage"));
    assert_eq!(runner.commands, expected);
    assert!(appimage.is_file());
    assert!(!stale.exists(), "an earlier build's AppImage was left");
}

#[test]
fn linux_arm64_bundles_the_appimage() {
    let test_environment = environment();
    let environment = &test_environment.environment;
    let target = "aarch64-unknown-linux-gnu";
    let appimage =
        bundle_directory(environment, target, "appimage").join("Runvil-Workshop.AppImage");
    let mut runner = FakeRunner::with_responses(vec![
        node_found(),
        writes(vec![appimage.clone()], success("")),
    ]);

    build_bundle(&request(target), environment, &mut runner).expect("bundle");

    assert_eq!(
        runner.commands,
        expected_tauri_commands(environment, target, "appimage")
    );
    assert!(appimage.is_file());
}

#[test]
fn macos_bundles_runvil_workshop_app_without_unsigned_config() {
    let test_environment = environment();
    let environment = &test_environment.environment;
    let target = "aarch64-apple-darwin";
    let directory = bundle_directory(environment, target, "macos");
    let workshop = directory
        .join("Runvil Workshop.app")
        .join("Contents")
        .join("MacOS")
        .join("rv-workshop");
    let stale = directory.join("Runvil.app.tar.gz");
    write_file(&stale, b"stale");
    let mut runner = FakeRunner::with_responses(vec![
        node_found(),
        writes(vec![workshop.clone()], success("")),
    ]);

    build_bundle(&request(target), environment, &mut runner).expect("bundle");

    assert_eq!(
        runner.commands,
        expected_tauri_commands(environment, target, "app")
    );
    assert!(workshop.is_file());
    assert!(!stale.exists(), "an earlier build's file was left");
}

#[test]
fn tauri_preflight_failure_runs_no_command() {
    let test_environment = environment();
    let target = "x86_64-unknown-linux-gnu";
    let mut runner = FakeRunner::default();
    std::fs::remove_file(&test_environment.environment.tauri_cli).expect("remove CLI");

    let error = build_bundle(&request(target), &test_environment.environment, &mut runner)
        .expect_err("no CLI");

    assert!(error.contains("npm ci --prefix ui"), "{error}");
    assert_eq!(runner.commands, []);
}
