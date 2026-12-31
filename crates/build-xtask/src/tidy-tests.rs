use super::*;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("build-xtask lives at <root>/crates/build-xtask")
        .to_path_buf()
}

#[test]
fn workshop_tier_dependencies_flow_one_way() {
    let violations = tier_dependency_violations(&workspace_root());
    assert!(
        violations.is_empty(),
        "tier violations:\n{}",
        violations.join("\n")
    );
}

#[test]
fn every_workspace_crate_inherits_workspace_lints() {
    let violations = lint_inheritance_violations(&workspace_root());
    assert!(
        violations.is_empty(),
        "lint violations:\n{}",
        violations.join("\n")
    );
}

#[test]
fn every_workspace_crate_has_the_invariants_marker() {
    let violations = marker_violations(&workspace_root());
    assert!(
        violations.is_empty(),
        "marker violations:\n{}",
        violations.join("\n")
    );
}

#[test]
fn agents_md_hierarchy_is_complete_and_stale_proof() {
    let violations = agents_md_violations(&workspace_root());
    assert!(
        violations.is_empty(),
        "AGENTS.md violations:\n{}",
        violations.join("\n")
    );
}

#[test]
fn a_tiered_crate_whose_manifest_is_missing_is_reported_not_skipped() {
    let root = tempfile::TempDir::new().expect("tempdir");
    std::fs::create_dir_all(root.path().join("crates")).expect("the crates directory creates");
    let violations = tier_dependency_violations(root.path());
    let tiered = packages(&[VOCABULARY, SERVICES, FEATURES, SERVER]);
    assert_eq!(
        violations.len(),
        tiered.len(),
        "every tiered crate's missing manifest is reported: {violations:?}"
    );
    for name in tiered {
        assert!(
            violations.iter().any(|v| v.contains(name)),
            "{name} is named in the violations: {violations:?}"
        );
    }
}

/// Writes a crate under `crates/<dir>/` named `name`, with the given
/// `lib.rs` docs.
fn write_crate(root: &Path, dir: &str, name: &str, lib_docs: &str) {
    let src = root.join("crates").join(dir).join("src");
    std::fs::create_dir_all(&src).expect("the crate source directory creates");
    std::fs::write(
        src.parent().expect("src has a parent").join("Cargo.toml"),
        format!("[package]\nname = \"{name}\"\n[lints]\nworkspace = true\n"),
    )
    .expect("the manifest writes");
    std::fs::write(src.join("lib.rs"), lib_docs).expect("lib.rs writes");
}

const MARKED: &str = "//! Status bar.\n//!\n//! ## Invariants\n//!\n//! - none\n";
const UNMARKED: &str = "//! Status bar, with no invariants block.\n";

#[test]
fn a_workshop_crate_without_the_marker_is_a_violation() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_crate(root.path(), "workshop-status", "workshop-status", UNMARKED);
    let violations = marker_violations(root.path());
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0].contains("workshop-status") && violations[0].contains(INVARIANT_MARKER),
        "the crate and the missing marker are named: {violations:?}"
    );
}

#[test]
fn a_workshop_crate_whose_manifest_has_no_package_name_is_reported_not_skipped() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_crate(root.path(), "workshop-status", "workshop-status", UNMARKED);
    let manifest = root
        .path()
        .join("crates")
        .join("workshop-status")
        .join("Cargo.toml");
    std::fs::write(&manifest, "[lints]\nworkspace = true\n").expect("the manifest rewrites");
    let violations = marker_violations(root.path());
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0].contains("workshop-status") && violations[0].contains("no package name"),
        "the directory and the failure mode are named: {violations:?}"
    );
}

#[test]
fn a_manifest_read_failure_is_reported_once_across_the_checks() {
    let root = tempfile::TempDir::new().expect("tempdir");
    let dir = root.path().join("crates").join("broken");
    std::fs::create_dir_all(&dir).expect("the crate directory creates");
    std::fs::write(dir.join("Cargo.toml"), "not [valid toml").expect("the manifest writes");
    let violations = marker_violations(root.path());
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0].contains("unparseable manifest"),
        "the marker check owns the walk's read failures: {violations:?}"
    );
    assert!(
        crate::product::product_boundary_violations(root.path()).is_empty(),
        "the two checks share one walk and report its read failures once"
    );
}

#[test]
fn the_workshop_desktop_app_without_the_marker_is_a_violation() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_crate(root.path(), "workshop", "workshop", UNMARKED);
    let violations = marker_violations(root.path());
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0].contains("workshop") && violations[0].contains(INVARIANT_MARKER),
        "the desktop app requires the invariants marker too: {violations:?}"
    );
}

#[test]
fn a_build_crate_without_the_marker_is_a_violation() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_crate(root.path(), "build-ui", "build-ui", UNMARKED);
    let violations = marker_violations(root.path());
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0].contains("build-ui") && violations[0].contains(INVARIANT_MARKER),
        "every workspace crate requires the invariants marker: {violations:?}"
    );
}

/// Writes a workspace root manifest that sets `unreachable_pub`, the one
/// workspace lint the inheritance check requires of the root.
fn write_root_manifest(root: &Path) {
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace.lints.rust]\nunreachable_pub = \"warn\"\n",
    )
    .expect("the root manifest writes");
}

#[test]
fn crates_that_inherit_the_workspace_lints_pass_with_or_without_the_marker() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_root_manifest(root.path());
    write_crate(root.path(), "build-ui", "build-ui", UNMARKED);
    write_crate(root.path(), "workshop-status", "workshop-status", MARKED);
    let violations = lint_inheritance_violations(root.path());
    assert!(violations.is_empty(), "{violations:?}");
}

#[test]
fn an_unmarked_crate_with_its_own_lint_table_is_reported() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_root_manifest(root.path());
    write_crate(root.path(), "build-ui", "build-ui", UNMARKED);
    std::fs::write(
        root.path()
            .join("crates")
            .join("build-ui")
            .join("Cargo.toml"),
        "[package]\nname = \"build-ui\"\n[lints.clippy]\npedantic = \"warn\"\n",
    )
    .expect("the manifest rewrites");
    let violations = lint_inheritance_violations(root.path());
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0].contains("build-ui") && violations[0].contains("[lints] workspace = true"),
        "every crate, not only a marked one, must inherit: {violations:?}"
    );
}

#[test]
fn a_lint_inheritance_scan_that_finds_no_crate_fails() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_root_manifest(root.path());
    std::fs::create_dir_all(root.path().join("crates")).expect("the crates directory creates");
    let violations = lint_inheritance_violations(root.path());
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0].contains("scanned nothing"),
        "a check that read no crate cannot show any inherits: {violations:?}"
    );
}

#[test]
fn a_crate_whose_manifest_does_not_parse_is_held_to_lint_inheritance_not_skipped() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_root_manifest(root.path());
    write_crate(root.path(), "build-ui", "build-ui", UNMARKED);
    let dir = root.path().join("crates").join("broken");
    std::fs::create_dir_all(&dir).expect("the crate directory creates");
    std::fs::write(dir.join("Cargo.toml"), "not [valid toml").expect("the manifest writes");
    let violations = lint_inheritance_violations(root.path());
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0].contains("broken") && violations[0].contains("[lints] workspace = true"),
        "a crate that was never read cannot be shown to inherit: {violations:?}"
    );
}

/// A name no UTF-8 string can hold: a stray byte on unix, an unpaired
/// surrogate on windows.
#[cfg(unix)]
fn undecodable_name() -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(b"lib\xff".to_vec())
}

#[cfg(windows)]
fn undecodable_name() -> std::ffi::OsString {
    use std::os::windows::ffi::OsStringExt;
    std::ffi::OsString::from_wide(&[u16::from(b'l'), u16::from(b'i'), u16::from(b'b'), 0xd800])
}

#[test]
fn an_undecodable_path_component_keeps_its_place_in_the_relative_path() {
    let root = Path::new("root");
    let file = root
        .join("crates")
        .join(undecodable_name())
        .join("src")
        .join("lib.rs");
    let relative = slash_path(root, &file);
    assert_eq!(
        relative.split('/').count(),
        4,
        "a component that does not decode must not vanish and let the path \
         collide with an allowlist entry: {relative}"
    );
}

#[test]
fn tier_table_grants_each_tier_only_lower_tiers() {
    assert_eq!(allowed_dependencies("workshop-protocol"), Some(Vec::new()));
    assert_eq!(
        allowed_dependencies("workshop-registry"),
        Some(vec!["workshop-protocol"])
    );
    assert_eq!(
        allowed_dependencies("workshop-menu"),
        Some(packages(&[VOCABULARY]))
    );
    assert_eq!(
        allowed_dependencies("workshop-tools"),
        Some(packages(&[VOCABULARY]))
    );
    assert_eq!(
        allowed_dependencies("workshop-turn"),
        Some(packages(&[VOCABULARY, SERVICES]))
    );
    assert_eq!(
        allowed_dependencies("workshop-workspace"),
        Some(packages(&[VOCABULARY, SERVICES]))
    );
    assert_eq!(
        allowed_dependencies("workshop-agents"),
        Some(packages(&[VOCABULARY, SERVICES]))
    );
    assert_eq!(
        allowed_dependencies("workshop-server"),
        Some(packages(&[VOCABULARY, SERVICES, FEATURES]))
    );
    assert_eq!(allowed_dependencies("outside"), None);
}

fn write_agents_file(root: &Path, rel: &str, contents: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("agents parent dir creates");
    }
    std::fs::write(&path, contents).expect("agents file writes");
}

/// Builds a minimal compliant `AGENTS.md` hierarchy inside `root` for
/// isolated negative tests.
fn write_minimal_agents_tree(root: &Path) {
    write_agents_file(root, "AGENTS.md", "# Test Repo\n\n- Keep rules tight.\n");
    for rel_dir in AGGREGATE_AGENTS_DIRS {
        write_agents_file(
            root,
            &format!("{rel_dir}/AGENTS.md"),
            "# Family\n\nChildren live in subdirectories while shared configuration stays at this root.\n\n- Follow family rules.\n",
        );
    }
    write_agents_file(
        root,
        "ui/look/AGENTS.md",
        "# look\n\nProvides shared visual tokens and primitives. Application logic stays in the workbench package.\n",
    );
    write_agents_file(
        root,
        "ui/platform/AGENTS.md",
        "# platform\n\nSupplies product-free registries and lifecycle primitives. Concrete panels stay in the workbench package.\n",
    );
    write_agents_file(
        root,
        "crates/workshop-sample/AGENTS.md",
        "# workshop-sample\n\nOwns sample domain operations. Transport framing stays in the protocol crate.\n",
    );
    write_agents_file(
        root,
        "ui/app/src/sample/AGENTS.md",
        "# sample\n\nOwns the sample feature state and view. Native capabilities stay in `shell/`.\n",
    );
    write_agents_file(
        root,
        "ui/app/unit/sample/AGENTS.md",
        "# sample\n\nVerifies pure sample state transitions in plain Node. Rendered view checks stay in `test/sample/`.\n",
    );
    write_agents_file(
        root,
        "ui/app/test/sample/AGENTS.md",
        "# sample\n\nExercises mounted sample views against simulated DOM elements. Pure state checks stay in `unit/sample/`.\n",
    );
    // Excluded support directories under `ui/app/test/` require no charter.
    std::fs::create_dir_all(root.join("ui/app/test/helpers")).expect("helpers dir");
    std::fs::create_dir_all(root.join("ui/app/test/fixtures")).expect("fixtures dir");
}

#[test]
fn minimal_valid_agents_md_tree_passes_and_skips_test_helpers_and_fixtures() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_minimal_agents_tree(root.path());
    assert!(
        agents_md_violations(root.path()).is_empty(),
        "{:?}",
        agents_md_violations(root.path())
    );
}

#[test]
fn missing_leaf_or_aggregate_agents_md_is_reported() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_minimal_agents_tree(root.path());
    std::fs::remove_file(root.path().join("ui/app/src/AGENTS.md")).expect("remove aggregate");
    std::fs::remove_file(root.path().join("crates/workshop-sample/AGENTS.md"))
        .expect("remove leaf");
    let violations = agents_md_violations(root.path());
    assert_eq!(violations.len(), 2, "{violations:?}");
    assert!(
        violations
            .iter()
            .any(|v| v.contains("ui/app/src/AGENTS.md") && v.contains("missing")),
        "{violations:?}"
    );
    assert!(
        violations
            .iter()
            .any(|v| v.contains("crates/workshop-sample/AGENTS.md") && v.contains("missing")),
        "{violations:?}"
    );
}

#[test]
fn eighty_word_or_longer_leaf_and_aggregate_summaries_are_reported_while_79_passes() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_minimal_agents_tree(root.path());
    let seventy_nine_words = std::iter::repeat_n("word", 79)
        .collect::<Vec<_>>()
        .join(" ");
    write_agents_file(
        root.path(),
        "ui/AGENTS.md",
        &format!("# UI\n\n{seventy_nine_words}.\n\n- Extra rule.\n"),
    );
    write_agents_file(
        root.path(),
        "ui/app/unit/sample/AGENTS.md",
        &format!("# sample\n\n{seventy_nine_words}.\n"),
    );
    assert!(
        agents_md_violations(root.path()).is_empty(),
        "79 words is strictly under 80"
    );

    let eighty_words = std::iter::repeat_n("word", 80)
        .collect::<Vec<_>>()
        .join(" ");
    write_agents_file(
        root.path(),
        "ui/AGENTS.md",
        &format!("# UI\n\n{eighty_words}.\n\n- Extra rule.\n"),
    );
    write_agents_file(
        root.path(),
        "ui/app/unit/sample/AGENTS.md",
        &format!("# sample\n\n{eighty_words}.\n"),
    );
    let violations = agents_md_violations(root.path());
    assert_eq!(violations.len(), 2, "{violations:?}");
    assert!(
        violations
            .iter()
            .any(|v| v.contains("ui/AGENTS.md") && v.contains("80 words")),
        "{violations:?}"
    );
    assert!(
        violations
            .iter()
            .any(|v| v.contains("ui/app/unit/sample/AGENTS.md") && v.contains("80 words")),
        "{violations:?}"
    );
}

#[test]
fn multi_paragraph_leaf_agents_md_is_reported() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_minimal_agents_tree(root.path());
    write_agents_file(
        root.path(),
        "ui/app/src/sample/AGENTS.md",
        "# sample\n\nFirst short paragraph.\n\nSecond forbidden paragraph.\n",
    );
    let violations = agents_md_violations(root.path());
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0].contains("ui/app/src/sample/AGENTS.md")
            && violations[0].contains("exactly one paragraph"),
        "{violations:?}"
    );
}

#[test]
fn filename_and_dependency_leaks_in_leaf_aggregate_and_root_agents_md_are_reported() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_minimal_agents_tree(root.path());
    for leaked in [
        "src/bridge.rs",
        "main.ts",
        "docs-claims.mjs",
        "component.css",
        "package.json",
        "index.html",
    ] {
        write_agents_file(
            root.path(),
            "crates/workshop-sample/AGENTS.md",
            &format!("# workshop-sample\n\nOwns sample state inside `{leaked}`.\n"),
        );
        let violations = agents_md_violations(root.path());
        assert_eq!(
            violations.len(),
            1,
            "expected leaf violation for {leaked}: {violations:?}"
        );
        assert!(
            violations[0].contains(leaked),
            "expected `{leaked}` in violation: {violations:?}"
        );
    }

    // Reset leaf and test aggregate filename + dependency leaks.
    write_minimal_agents_tree(root.path());
    write_agents_file(
        root.path(),
        "crates/AGENTS.md",
        "# Crates\n\nEvery crate keeps `lib.rs` as a facade.\n\n- No Tauri imports outside shell.\n",
    );
    let agg_violations = agents_md_violations(root.path());
    assert_eq!(agg_violations.len(), 2, "{agg_violations:?}");
    assert!(
        agg_violations.iter().any(|v| v.contains("lib.rs")),
        "{agg_violations:?}"
    );
    assert!(
        agg_violations.iter().any(|v| v.contains("Tauri")),
        "{agg_violations:?}"
    );

    // Root AGENTS.md exempts ## Verification CLI commands but catches prose leaks.
    write_minimal_agents_tree(root.path());
    write_agents_file(
        root.path(),
        "AGENTS.md",
        "# Test Repo\n\n- Keep tokens in `component.css`.\n\n## Verification\n\n- Run `node --test ui/app/unit/docs-claims.mjs`.\n",
    );
    let root_violations = agents_md_violations(root.path());
    assert_eq!(root_violations.len(), 1, "{root_violations:?}");
    assert!(
        root_violations[0].contains("component.css"),
        "{root_violations:?}"
    );
}

#[test]
fn mismatched_leaf_heading_em_dash_and_workstation_path_are_reported() {
    let root = tempfile::TempDir::new().expect("tempdir");
    write_minimal_agents_tree(root.path());
    let workstation_path = ["C:", "Users", "alice", "repo"].join("/");
    write_agents_file(
        root.path(),
        "ui/look/AGENTS.md",
        &format!("# wrong-heading\n\nVisual layer \u{2014} stored under {workstation_path}.\n"),
    );
    let violations = agents_md_violations(root.path());
    assert_eq!(violations.len(), 3, "{violations:?}");
    assert!(
        violations
            .iter()
            .any(|v| v.contains("must start with `# look`")),
        "{violations:?}"
    );
    assert!(
        violations.iter().any(|v| v.contains("em-dash")),
        "{violations:?}"
    );
    assert!(
        violations.iter().any(|v| v.contains("workstation")),
        "{violations:?}"
    );
}
