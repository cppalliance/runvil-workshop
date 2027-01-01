//! Command-line parsing for the build and bundle modes.

use super::{BuildRequest, Profile};

pub(super) const USAGE: &str = "\
Build Workshop, or bundle it for one platform. `bundle` builds the release
profile and prints the platform's bundle directory,
target/<triple>/release/bundle/<windows|macos|appimage>, which holds
rv-workshop.exe on Windows, Runvil Workshop.app on macOS, or the AppImage on
Linux. The Runvil Suite installers are built from that bundle in
cppalliance/runvil. Both modes statically link all five first-party Plugins.

USAGE:
    cargo workshop [--release] [--target <triple>]
    cargo workshop bundle [--target <triple>]

OPTIONS:
    --release           Build Workshop with Cargo's release profile
    --target <triple>   Build for this target triple instead of the host
    -h, --help          Print this help
";

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Request {
    Build(BuildRequest),
    Bundle(BundleRequest),
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct BundleRequest {
    pub(super) target: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Flag {
    Release,
    Target,
}

impl Flag {
    fn name(self) -> &'static str {
        match self {
            Self::Release => "--release",
            Self::Target => "--target",
        }
    }
}

#[derive(Debug, Default)]
struct Options {
    release: bool,
    target: Option<String>,
}

impl Options {
    fn parse(args: &[String], allowed: &[Flag]) -> Result<Self, anyhow::Error> {
        let mut options = Self::default();
        let mut index = 0;
        while index < args.len() {
            let argument = args[index].as_str();
            let flag = allowed
                .iter()
                .copied()
                .find(|flag| flag.name() == argument)
                .ok_or_else(|| usage_error(&format!("unsupported argument `{argument}`")))?;
            if options.seen(flag) {
                return Err(usage_error(&format!("duplicate argument `{argument}`")));
            }
            match flag {
                Flag::Release => options.release = true,
                Flag::Target => {
                    let value = args
                        .get(index + 1)
                        .filter(|value| !value.starts_with('-'))
                        .ok_or_else(|| usage_error("argument `--target` needs a target triple"))?;
                    if !valid_target_triple(value) {
                        return Err(usage_error(&format!(
                            "argument `--target` needs a valid target triple, got `{value}`"
                        )));
                    }
                    options.target = Some(value.clone());
                    index += 1;
                }
            }
            index += 1;
        }
        Ok(options)
    }

    fn seen(&self, flag: Flag) -> bool {
        match flag {
            Flag::Release => self.release,
            Flag::Target => self.target.is_some(),
        }
    }
}

pub(super) fn parse_arguments(args: &[String]) -> Result<Request, anyhow::Error> {
    if let Some((mode, rest)) = args.split_first()
        && mode == "bundle"
    {
        if rest.iter().any(|argument| argument == "--release") {
            return Err(usage_error(
                "`bundle` always builds the release profile; drop `--release`",
            ));
        }
        let options = Options::parse(rest, &[Flag::Target])?;
        return Ok(Request::Bundle(BundleRequest {
            target: options.target,
        }));
    }
    let options = Options::parse(args, &[Flag::Release, Flag::Target])?;
    Ok(Request::Build(BuildRequest {
        profile: if options.release {
            Profile::Release
        } else {
            Profile::Debug
        },
        target: options.target,
    }))
}

fn usage_error(message: &str) -> anyhow::Error {
    anyhow::anyhow!("{message}\n\n{USAGE}")
}

pub(super) fn valid_target_triple(target: &str) -> bool {
    let parts: Vec<&str> = target.split('-').collect();
    parts.len() >= 3
        && parts.iter().all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_')
        })
}
