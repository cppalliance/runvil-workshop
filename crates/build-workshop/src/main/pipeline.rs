//! Target discovery, the Workshop build, and subprocess diagnostics.

use std::ffi::OsString;
use std::io;

use super::args::valid_target_triple;
use super::{
    BuildEnvironment, BuildRequest, CommandRunner, CommandSpec, OutputMode, Profile, plugin,
};

pub(super) fn build_workshop(
    request: &BuildRequest,
    environment: &BuildEnvironment,
    runner: &mut impl CommandRunner,
) -> Result<(), String> {
    let target = resolve_target(request.target.as_deref(), environment, runner)?;
    let build = cargo_build_command(environment, request);
    run_checked(runner, &build, "Workshop build")?;
    let mut profile = environment.target_root.clone();
    if request.target.is_some() {
        profile.push(&target);
    }
    profile.push(request.profile.directory());
    plugin::place(&plugin::built_libraries(&profile, &target), &profile)
        .map_err(|reason| format!("cannot place Workshop's Plugins beside it: {reason}"))
}

pub(super) fn resolve_target(
    target: Option<&str>,
    environment: &BuildEnvironment,
    runner: &mut impl CommandRunner,
) -> Result<String, String> {
    match target {
        Some(target) => Ok(target.to_owned()),
        None => discover_host_target(environment, runner),
    }
}

fn discover_host_target(
    environment: &BuildEnvironment,
    runner: &mut impl CommandRunner,
) -> Result<String, String> {
    let output = run_checked(
        runner,
        &CommandSpec {
            program: environment.cargo.clone(),
            args: vec![OsString::from("-vV")],
            current_dir: environment.workspace_root.clone(),
            envs: Vec::new(),
            output_mode: OutputMode::Capture,
        },
        "Cargo host discovery",
    )?;
    output
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .filter(|target| valid_target_triple(target))
        .map(str::to_owned)
        .ok_or_else(|| "Cargo host triple was absent or malformed in `cargo -vV` output".to_owned())
}

fn cargo_build_command(environment: &BuildEnvironment, request: &BuildRequest) -> CommandSpec {
    let mut args = vec![
        OsString::from("build"),
        OsString::from("-p"),
        OsString::from("workshop"),
    ];
    if request.profile == Profile::Release {
        args.push(OsString::from("--release"));
    }
    if let Some(target) = &request.target {
        args.push(OsString::from("--target"));
        args.push(OsString::from(target));
    }
    CommandSpec {
        program: environment.cargo.clone(),
        args,
        current_dir: environment.workspace_root.clone(),
        envs: environment.cargo_envs(),
        output_mode: OutputMode::Inherit,
    }
}

pub(super) fn run_checked(
    runner: &mut impl CommandRunner,
    command: &CommandSpec,
    label: &str,
) -> Result<String, String> {
    let result = runner.run(command).map_err(|error| {
        if error.kind() == io::ErrorKind::Interrupted {
            format!("{label} canceled: {error}")
        } else {
            format!("{label} could not start: {error}")
        }
    })?;
    if result.success {
        if runner.cancel_observed() {
            return Err(format!("{label} canceled after child completion"));
        }
        return Ok(result.stdout);
    }
    let detail = if result.stderr.trim().is_empty() {
        String::new()
    } else {
        format!(": {}", result.stderr.trim())
    };
    Err(format!("{label} failed{detail}"))
}
