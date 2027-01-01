//! Failure and cancellation paths in both build modes.

use super::bundle_tests::{node_found, request};
use super::*;

#[test]
fn a_failed_or_canceled_build_reports_the_error() {
    let triple = "x86_64-pc-windows-msvc";
    for (response, expected) in [
        (
            failure("workshop broke"),
            "Workshop build failed: workshop broke",
        ),
        (
            FakeResponse::SpawnFailed(io::ErrorKind::NotFound, "missing Cargo"),
            "Workshop build could not start: missing Cargo",
        ),
        (FakeResponse::CanceledAfterStart, "Workshop build canceled"),
        (
            FakeResponse::CompletedAndCanceled,
            "Workshop build canceled after child completion",
        ),
    ] {
        let test = environment();
        let mut runner = FakeRunner::with_responses(vec![response]);
        let error = build_workshop(
            &BuildRequest {
                profile: Profile::Debug,
                target: Some(triple.to_owned()),
            },
            &test.environment,
            &mut runner,
        )
        .expect_err("failed build");
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn malformed_host_output_fails_before_bundling() {
    let test_environment = environment();
    let environment = &test_environment.environment;
    let mut runner = FakeRunner::with_responses(vec![success("cargo 1.89.0\n")]);

    let error = build_bundle(&BundleRequest { target: None }, environment, &mut runner)
        .expect_err("missing host");

    assert!(error.contains("Cargo host triple"), "{error}");
    assert_eq!(runner.commands.len(), 1);
}

#[test]
fn cancellation_during_preflight_preserves_the_previous_bundle() {
    let test = environment();
    let target = "x86_64-unknown-linux-gnu";
    let previous = test
        .environment
        .target_root
        .join(target)
        .join("release/bundle/appimage/Runvil-Workshop.AppImage");
    write_file(&previous, b"previous");
    let mut runner = FakeRunner::with_responses(vec![FakeResponse::CompletedAndCanceled]);
    let error = build_bundle(&request(target), &test.environment, &mut runner)
        .expect_err("canceled preflight");
    assert!(error.contains("canceled after child completion"), "{error}");
    assert!(previous.is_file());
    assert_eq!(runner.commands.len(), 1);
}

#[test]
fn windows_failed_bundle_preserves_the_previous_staged_binary() {
    let test = environment();
    let target = "x86_64-pc-windows-msvc";
    let previous = test
        .environment
        .target_root
        .join(target)
        .join("release/bundle/windows/rv-workshop.exe");
    write_file(&previous, b"previous");
    let mut runner = FakeRunner::with_responses(vec![failure("compile error")]);
    let error = build_bundle(&request(target), &test.environment, &mut runner)
        .expect_err("failed Windows bundle");
    assert!(
        error.contains("Workshop bundle failed: compile error"),
        "{error}"
    );
    assert!(previous.is_file());
    assert_eq!(runner.commands.len(), 1);
}

#[test]
fn bundle_failures_report_the_failed_command() {
    for (response, expected) in [
        (
            failure("bundle broke"),
            "Workshop bundle failed: bundle broke",
        ),
        (
            FakeResponse::SpawnFailed(io::ErrorKind::NotFound, "node not found"),
            "Workshop bundle could not start: node not found",
        ),
        (
            FakeResponse::CanceledBeforeStart,
            "Workshop bundle canceled",
        ),
        (
            FakeResponse::CompletedAndCanceled,
            "Workshop bundle canceled after child completion",
        ),
    ] {
        let test = environment();
        let mut runner = FakeRunner::with_responses(vec![node_found(), response]);
        let error = build_bundle(
            &request("x86_64-unknown-linux-gnu"),
            &test.environment,
            &mut runner,
        )
        .expect_err("bundle failure");
        assert!(error.contains(expected), "{error}");
        assert_eq!(runner.commands.len(), 2);
    }
}

#[test]
fn an_unsupported_target_fails_before_building() {
    let test_environment = environment();
    let mut runner = FakeRunner::default();

    let error = build_bundle(
        &request("x86_64-unknown-freebsd"),
        &test_environment.environment,
        &mut runner,
    )
    .expect_err("unsupported target");

    assert!(error.contains("x86_64-unknown-freebsd"), "{error}");
    assert_eq!(runner.commands, []);
}

#[test]
fn a_missing_node_fails_before_the_bundle() {
    let test_environment = environment();
    let environment = &test_environment.environment;
    let target = "x86_64-unknown-linux-gnu";
    let mut runner = FakeRunner::with_responses(vec![FakeResponse::SpawnFailed(
        io::ErrorKind::NotFound,
        "program not found",
    )]);

    let error = build_bundle(&request(target), environment, &mut runner).expect_err("missing node");

    assert!(
        error.contains("the Tauri CLI runs on `node` from PATH) could not start"),
        "{error}"
    );
    assert_eq!(runner.commands.len(), 1);
}
