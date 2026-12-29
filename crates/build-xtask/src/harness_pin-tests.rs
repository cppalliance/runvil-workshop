//! The runvil-core pin over this workspace, plus fixtures that each
//! rule fails for the entry that breaks it, every spelling of the
//! repository's URL matches, and a git dependency on another repository
//! is left alone.

use super::*;
use crate::product::test_support::{workspace_root, write_crate};

/// The `git` field of a dependency on the repository, spelled out here so
/// the fixtures do not follow the constant they test.
const GIT: &str = "git = \"https://github.com/cppalliance/runvil-core\"";

/// The commit the fixtures pin.
const REV: &str = "732429962c5873458213bb0072a0828a40ee4fb6";

/// A second commit, which sorts before [`REV`].
const OTHER_REV: &str = "03a9fa37d2fe690d42ee0aa5c7a8289173e8e0f2";

/// A fake workspace root whose `Cargo.toml` is `manifest`, with an empty
/// `crates/` directory.
fn workspace(manifest: &str) -> tempfile::TempDir {
    let root = tempfile::TempDir::new().expect("tempdir");
    std::fs::write(root.path().join("Cargo.toml"), manifest).expect("the root manifest writes");
    std::fs::create_dir_all(root.path().join("crates")).expect("the crates directory creates");
    root
}

#[test]
fn the_workspace_takes_only_the_public_agent_crates() {
    let violations = harness_pin_violations(&workspace_root());
    assert!(
        violations.is_empty(),
        "runvil-core pin violations:\n{}",
        violations.join("\n")
    );
}

#[test]
fn the_native_crates_and_plugins_share_one_rev() {
    let root = workspace(&format!(
        "[workspace.dependencies]\n\
         base64 = \"0.22\"\n\
         workshop-protocol = {{ path = \"crates/workshop/protocol\" }}\n\
         runvil-context = {{ {GIT}, rev = \"{REV}\" }}\n\
         runvil-host = {{ version = \"0.3.0\", {GIT}, rev = \"{REV}\" }}\n\
         runvil-plugin-sdk = {{ version = \"0.16.0\", {GIT}, rev = \"{REV}\" }}\n\
         runvil-prompt = {{ {GIT}, rev = \"{REV}\" }}\n\
         runvil-speech = {{ {GIT}, rev = \"{REV}\" }}\n\
         runvil-types = {{ {GIT}, rev = \"{REV}\" }}\n\
         plugin-mcp = {{ package = \"plugin-mcp-client\", {GIT}, rev = \"{REV}\" }}\n\
         lexical-plugin = {{ package = \"plugin-lexical\", {GIT}, rev = \"{REV}\" }}\n\
         rag-plugin = {{ package = \"plugin-rag\", {GIT}, rev = \"{REV}\" }}\n\
         terminal-plugin = {{ package = \"plugin-terminal\", {GIT}, rev = \"{REV}\" }}\n\
         urls-plugin = {{ package = \"plugin-urls\", {GIT}, rev = \"{REV}\" }}\n\
         std-plugin = {{ package = \"plugin-std\", {GIT}, rev = \"{REV}\" }}\n\
         bashkit-plugin = {{ package = \"plugin-bashkit\", {GIT}, rev = \"{REV}\" }}\n\
         web-plugin = {{ package = \"plugin-web\", {GIT}, rev = \"{REV}\" }}\n"
    ));
    write_crate(
        root.path(),
        "workshop/tools",
        "workshop-tools",
        "[dependencies]\nrunvil-host.workspace = true\nplugin-mcp = { workspace = true }\n\
         [dev-dependencies]\nworkshop-protocol.workspace = true\n",
    );
    let violations = harness_pin_violations(root.path());
    assert!(violations.is_empty(), "{violations:?}");
}

#[test]
fn the_old_facade_client_and_internal_crates_are_rejected() {
    for package in [
        "runvil",
        "runvil-harness",
        "harness-client",
        "harness-plugin-loader",
        "runvil-client",
        "runvil-keys",
        "plugin-mcp",
        "speech-engine",
    ] {
        let root = workspace(&format!(
            "[workspace.dependencies]\n\
             runvil-host = {{ {GIT}, rev = \"{REV}\" }}\n\
             {package} = {{ {GIT}, rev = \"{REV}\" }}\n"
        ));
        let violations = harness_pin_violations(root.path());
        assert_eq!(
            violations,
            [format!(
                "[workspace.dependencies] {package}: {package} comes from runvil-core; \
                 crates here may take only plugin-bashkit, plugin-lexical, plugin-mcp-client, \
                 plugin-rag, plugin-std, plugin-terminal, plugin-urls, plugin-web, \
                 runvil-context, runvil-host, runvil-plugin-sdk, runvil-prompt, \
                 runvil-speech, and runvil-types from it"
            )]
        );
    }
}

#[test]
fn a_renamed_entry_is_reported_by_its_package_name() {
    let root = workspace(&format!(
        "[workspace.dependencies]\n\
         engine = {{ package = \"runvil-engine\", {GIT}, rev = \"{REV}\" }}\n\
         host = {{ package = \"runvil-host\", {GIT}, rev = \"{REV}\" }}\n"
    ));
    let violations = harness_pin_violations(root.path());
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0]
            .starts_with("[workspace.dependencies] engine: runvil-engine comes from runvil-core;"),
        "the key locates the entry and the package names the crate: {violations:?}"
    );
}

#[test]
fn an_entry_with_a_branch_and_no_rev_is_reported() {
    for pin in ["branch = \"main\"", "tag = \"v0.3.0\""] {
        let root = workspace(&format!(
            "[workspace.dependencies]\n\
             runvil-host = {{ {GIT}, {pin} }}\n\
             runvil-context = {{ {GIT}, rev = \"{REV}\" }}\n"
        ));
        let violations = harness_pin_violations(root.path());
        assert_eq!(
            violations,
            [
                "[workspace.dependencies] runvil-host: comes from runvil-core with no rev; \
                 required one pinned commit"
            ],
            "{pin}"
        );
    }
}

#[test]
fn two_different_revs_are_reported_once() {
    let root = workspace(&format!(
        "[workspace.dependencies]\n\
         runvil-host = {{ {GIT}, rev = \"{REV}\" }}\n\
         runvil-types = {{ {GIT}, rev = \"{REV}\" }}\n\
         runvil-context = {{ {GIT}, rev = \"{OTHER_REV}\" }}\n"
    ));
    let violations = harness_pin_violations(root.path());
    assert_eq!(
        violations,
        [format!(
            "[workspace.dependencies]: the entries from runvil-core name 2 commits \
             ({OTHER_REV}, {REV}); required one, because two commits are two copies of every \
             type the crates share"
        )]
    );
}

#[test]
fn a_member_naming_the_repository_directly_is_reported() {
    let root = workspace(&format!(
        "[workspace.dependencies]\nrunvil-host = {{ {GIT}, rev = \"{REV}\" }}\n"
    ));
    write_crate(
        root.path(),
        "workshop/server",
        "workshop-server",
        &format!(
            "[dependencies]\nrunvil-host = {{ {GIT}, rev = \"{REV}\" }}\n\
             [dev-dependencies]\nrunvil-types.workspace = true\n"
        ),
    );
    write_crate(
        root.path(),
        "workshop/desktop",
        "workshop",
        &format!(
            "[target.'cfg(windows)'.dependencies]\nrunvil-context = {{ {GIT}, rev = \"{REV}\" }}\n"
        ),
    );
    let mut violations = harness_pin_violations(root.path());
    violations.sort();
    assert_eq!(
        violations,
        [
            "workshop-server: runvil-host names runvil-core directly; required \
             runvil-host.workspace = true",
            "workshop: runvil-context names runvil-core directly; required \
             runvil-context.workspace = true",
        ]
    );
}

#[test]
fn the_git_suffix_and_a_trailing_slash_still_match() {
    for url in [
        "https://github.com/cppalliance/runvil-core.git",
        "https://github.com/cppalliance/runvil-core/",
        "https://github.com/cppalliance/runvil-core.git/",
        "https://GitHub.com/CppAlliance/Runvil-Core",
    ] {
        let root = workspace(&format!(
            "[workspace.dependencies]\n\
             harness-runner = {{ git = \"{url}\", rev = \"{REV}\" }}\n"
        ));
        write_crate(
            root.path(),
            "workshop/server",
            "workshop-server",
            &format!("[dependencies]\nrunvil-host = {{ git = \"{url}\", rev = \"{REV}\" }}\n"),
        );
        let violations = harness_pin_violations(root.path());
        assert_eq!(violations.len(), 2, "{url}: {violations:?}");
        assert!(
            violations[0].starts_with("[workspace.dependencies] harness-runner: harness-runner")
                && violations[1].starts_with("workshop-server: runvil-host names runvil-core"),
            "{url} names the repository in the root manifest and in a member: {violations:?}"
        );
    }
}

#[test]
fn a_git_dependency_on_another_repository_is_ignored() {
    let other = "git = \"https://github.com/cppalliance/runvil-plugin-api\"";
    let near = "git = \"https://github.com/cppalliance/runvil-core-tools\"";
    let root = workspace(&format!(
        "[workspace.dependencies]\n\
         runvil-host = {{ {GIT}, rev = \"{REV}\" }}\n\
         runvil-plugin-sdk = {{ {other}, branch = \"main\" }}\n\
         harness-runner = {{ {near}, rev = \"{OTHER_REV}\" }}\n"
    ));
    write_crate(
        root.path(),
        "workshop/plugin-std",
        "workshop-plugin-std",
        &format!("[dependencies]\nrunvil-plugin-sdk = {{ {other}, rev = \"{OTHER_REV}\" }}\n"),
    );
    let violations = harness_pin_violations(root.path());
    assert!(
        violations.is_empty(),
        "another repository's crates, pins, and commits are not this check's: {violations:?}"
    );
}

#[test]
fn an_unreadable_or_unparseable_root_manifest_is_reported() {
    let missing = tempfile::TempDir::new().expect("tempdir");
    let broken = workspace("not [valid toml");
    for (root, problem) in [
        (&missing, ": unreadable manifest: "),
        (&broken, ": unparseable manifest: "),
    ] {
        let manifest = root.path().join("Cargo.toml");
        let violations = harness_pin_violations(root.path());
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(
            violations[0].starts_with(&manifest.display().to_string())
                && violations[0].contains(problem),
            "a table that was never read cannot be shown pinned: {violations:?}"
        );
    }
}
