//! `workshop.toml` loading tests: parsing, interpolation, and defaults,
//! driven through the public API.

use std::path::{Path, PathBuf};

use workshop_support::{Config, ConfigError, MountConfig};

const UNSET: &str = "${RVG_WB_DEFINITELY_UNSET_XYZ}";

/// Writes `body` to `name` in a fresh temp directory and loads it.
fn load_fixture(name: &str, body: &str) -> (tempfile::TempDir, Result<Config, ConfigError>) {
    let Ok(dir) = tempfile::TempDir::new() else {
        panic!("tempdir");
    };
    let path = dir.path().join(name);
    if let Err(err) = std::fs::write(&path, body) {
        panic!("write fixture: {err}");
    }
    let result = Config::load(&path);
    (dir, result)
}

const INTERPOLATION_CASES: &[(&str, &str, &str)] = &[
    ("explicit", "custom", "custom"),
    ("double_dollar", "cost $$5", "cost $5"),
    ("lone_dollar", "price $5", "price $5"),
    ("trailing_dollar", "end$", "end$"),
    ("unset", UNSET, ""),
    ("escaped_var", "$${X}", "${X}"),
];

/// Invalid TOML cases: `(label, raw_toml, is_interpolation)`.
const REJECTED_TOML_CASES: &[(&str, &str, bool)] = &[
    ("unknown_section", "[u]\nk=\"x\"", false),
    ("malformed_toml", "[server\n", false),
    ("unclosed_server", "[server]\nbind=\"${X\"", true),
    ("unclosed_nested", "[agents]\nmcp=\"${X\"", true),
];

/// Explicit override row: `(label, extra, bind, state_dir, mcp, plugins)`.
type OverrideRow = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
);

const OVERRIDE_CASES: &[OverrideRow] = {
    const D: &str = "127.0.0.1:7910";
    const B: &str = "127.0.0.1:9000";
    &[
        ("defaults", "", D, None, None, None),
        (
            "bind",
            "[server]\nbind=\"127.0.0.1:9000\"",
            B,
            None,
            None,
            None,
        ),
        (
            "state",
            "[server]\nstate_dir=\"s\"",
            D,
            Some("s"),
            None,
            None,
        ),
        (
            "mcp",
            "[agents]\nmcp=\"m.json\"",
            D,
            None,
            Some("m.json"),
            None,
        ),
        (
            "plugins",
            "[agents]\nplugins=\"p\"",
            D,
            None,
            None,
            Some("p"),
        ),
    ]
};

#[test]
fn a_prompt_directory_is_not_a_chat_setting() {
    let result = Config::from_toml_str("[agents]\npath=\"a\"");
    assert!(matches!(result, Err(ConfigError::Parse { .. })));
}

#[test]
fn interpolation_applies_only_to_values_in_native_settings() {
    for &(label, raw, expected) in INTERPOLATION_CASES {
        let raw = format!("# ${{UNCLOSED\n[agents]\nmcp = \"{raw}\"\n");
        let cfg = Config::from_toml_str(&raw).unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(cfg.agents.mcp, Some(PathBuf::from(expected)), "{label}");
    }
    let path = std::env::var("PATH").expect("PATH is set");
    let raw = format!("[agents]\nplugins=\"${{PATH}}\"\nmcp=\"{UNSET}mcp.json\"\n");
    let cfg = Config::from_toml_str(&raw).expect("env interpolation parses");
    assert_eq!(cfg.agents.plugins, Some(PathBuf::from(path)));
    assert_eq!(cfg.agents.mcp, Some(PathBuf::from("mcp.json")));
}

#[test]
fn defaults_anchor_and_explicit_overrides_stay_verbatim() {
    for &(label, extra, bind, state_dir, mcp, plugins) in OVERRIDE_CASES {
        let (dir, loaded) = load_fixture("workshop.toml", extra);
        let cfg = loaded.unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(cfg.server.bind, bind, "{label}: bind");
        assert_eq!(
            cfg.server.state_dir,
            state_dir.map_or_else(|| dir.path().to_path_buf(), PathBuf::from),
            "{label}: state_dir"
        );
        assert_eq!(cfg.agents.mcp, mcp.map(PathBuf::from), "{label}: mcp");
        assert_eq!(
            cfg.agents.plugins,
            plugins.map(PathBuf::from),
            "{label}: plugins"
        );
    }

    let cfg = Config::from_toml_str("").expect("in-memory fixture parses");
    assert_eq!(cfg.server.bind, "127.0.0.1:7910");
    assert_eq!(cfg.server.state_dir, PathBuf::from("."));
    assert_eq!(cfg.agents.mcp, None);
    assert_eq!(cfg.agents.plugins, None);
}

#[test]
fn rejected_toml_inputs_report_the_expected_error_kind() {
    for &(label, raw, is_interp) in REJECTED_TOML_CASES {
        let err = Config::from_toml_str(raw).expect_err(&format!("{label}: must fail"));
        if is_interp {
            assert!(
                matches!(err, ConfigError::Interpolation { .. })
                    && err.to_string().starts_with("interpolation: "),
                "{label}: {err:?}"
            );
        } else {
            assert!(matches!(err, ConfigError::Parse { .. }), "{label}: {err:?}");
        }
    }
}

#[test]
fn file_load_errors_classify_and_name_their_path() {
    let missing = Config::load(Path::new("definitely-missing-workshop.toml")).expect_err("missing");
    assert!(
        matches!(missing, ConfigError::NotFound { .. })
            && missing
                .to_string()
                .contains("definitely-missing-workshop.toml")
    );

    let dir = tempfile::TempDir::new().expect("tempdir");
    let unreadable = dir.path().join("workshop.toml");
    std::fs::create_dir(&unreadable).expect("dir in file place");
    assert!(matches!(
        Config::load(&unreadable),
        Err(ConfigError::Read { .. })
    ));

    let (_dir, broken) = load_fixture("broken-workshop.toml", "[server\n");
    let err = broken.expect_err("malformed TOML fails");
    assert!(
        matches!(err, ConfigError::Parse { .. })
            && err.to_string().contains("broken-workshop.toml")
    );
}

#[test]
fn the_agents_mounts_setting_parses_its_table() {
    let source = std::env::temp_dir();
    let raw = format!(
        "[[agents.mounts]]\nsource = '{}'\nat = \"/~/Downloads\"\n",
        source.to_str().expect("the temp directory is Unicode")
    );
    let config = Config::from_toml_str(&raw).expect("fixture parses");
    let bare = Config::from_toml_str("").expect("empty settings parse");
    assert_eq!(
        (config.agents.mounts, bare.agents.mounts),
        (
            Vec::from([MountConfig {
                source,
                at: "/~/Downloads".to_owned(),
            }]),
            Vec::new()
        )
    );
}

#[test]
fn an_agents_mounts_entry_that_cannot_be_mounted_is_refused() {
    let source = std::env::temp_dir();
    let source = source.to_str().expect("the temp directory is Unicode");
    let refused = |mounts: &str| match Config::from_toml_str(mounts) {
        Err(error @ ConfigError::Mount { .. }) => error.to_string(),
        Err(error @ ConfigError::Parse { .. }) => std::error::Error::source(&error)
            .map(ToString::to_string)
            .unwrap_or_default(),
        other => format!("{other:?}"),
    };
    let found = [
        refused("[[agents.mounts]]\nsource = \"~/Downloads\"\nat = \"/d\"\n"),
        refused("[[agents.mounts]]\nsource = \"${RUNVIL_TEST_NEVER_SET}/\"\nat = \"/d\"\n"),
        refused(&format!(
            "[[agents.mounts]]\nsource = '{source}'\nat = \"${{RUNVIL_TEST_NEVER_SET}}/x\"\n"
        )),
        refused(&format!(
            "[[agents.mounts]]\nsource = '{source}'\nat = '/a\\..'\n"
        )),
        refused(&format!(
            "[[agents.mounts]]\nsource = '{source}'\nat = \"/x\"\n\n\
            [[agents.mounts]]\nsource = '{source}'\nat = \"/x/\"\n"
        )),
        refused(&format!(
            "[[agents.mounts]]\nsource = '{source}'\nat = \"/x\"\nwritable = true\n"
        )),
        refused(&format!(
            "[[agents.mounts]]\nsource = '{source}'\nat = \"/x\"\nwritable = \"${{RUNVIL_TEST_NEVER_SET}}\"\n"
        )),
        refused(&format!(
            "[[agents.mount]]\nsource = '{source}'\nat = \"/x\"\n"
        )),
    ];
    assert_eq!(
        found,
        [
            "agents.mounts: the source \"~/Downloads\" is not an absolute path".to_owned(),
            "agents.mounts: the variable `RUNVIL_TEST_NEVER_SET` in `source` is not set or is empty"
                .to_owned(),
            "agents.mounts: the variable `RUNVIL_TEST_NEVER_SET` in `at` is not set or is empty"
                .to_owned(),
            r#"agents.mounts: the path "/a\\.." is not an absolute virtual path below the root"#
                .to_owned(),
            "agents.mounts: two mounts share the path \"/x\"".to_owned(),
            "unknown field `writable`, expected `source` or `at`\nin `agents.mounts`\n".to_owned(),
            "unknown field `writable`, expected `source` or `at`\nin `agents.mounts`\n".to_owned(),
            "unknown field `mount`, expected one of `mcp`, `plugins`, `mounts`\nin `agents`\n"
                .to_owned(),
        ]
    );
}
