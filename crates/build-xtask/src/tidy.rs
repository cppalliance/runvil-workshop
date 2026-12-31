//! Tidy-style architecture checks for the workshop server decomposition,
//! the product boundary (run from `product`), the pin on the crates that
//! come from runvil-core (run from `harness_pin`), the doctest ban over
//! every workspace crate (run from `no_doctests`), the `Debug` trait's one
//! spelling over every workspace crate (run from `debug_spelling`), the
//! unsafe allowlist (run from `unsafe_allowlist`), and the `AGENTS.md`
//! hierarchy check.
//!
//! Each check returns a list of human-readable violations. The `#[test]`
//! wrappers assert the lists are empty, so `cargo test -p build-xtask`
//! enforces the architecture; `cargo xtask tidy` prints the same report
//! on demand. The lint inheritance check binds every workspace crate. The
//! shared walk's read failures are reported by `marker_violations`, their
//! one owner.

use std::fs;
use std::path::{Path, PathBuf};

/// Tier 0: vocabulary crates. No internal `workshop-*` dependencies.
const VOCABULARY: &[&str] = &["workshop-protocol", "workshop-registry", "workshop-support"];
/// Tier 1: domain services. Depend on vocabulary crates only.
const SERVICES: &[&str] = &["workshop-menu", "workshop-status", "workshop-tools"];
/// Tier 2: features. Depend on vocabulary and service crates.
const FEATURES: &[&str] = &[
    "workshop-agents",
    "workshop-turn",
    "workshop-user-state",
    "workshop-workspace",
];
/// Tier 3: the server. May depend on every lower tier.
const SERVER: &[&str] = &["workshop-server"];

/// Marker in a crate's `lib.rs` (or `main.rs`) crate docs. Mandatory for
/// every workspace crate. The `new-crate` scaffolder emits it.
const INVARIANT_MARKER: &str = "//! ## Invariants";

/// Exclusive upper bound (`words < 80`, i.e. at most 79 words) for any leaf
/// `AGENTS.md` paragraph and any aggregate `AGENTS.md` opening summary paragraph.
const AGENTS_SUMMARY_WORD_LIMIT: usize = 80;

/// Aggregate directories required to carry a multi-section `AGENTS.md`
/// opening with a `<80-word` summary paragraph.
const AGGREGATE_AGENTS_DIRS: &[&str] = &[
    "crates",
    "ui",
    "ui/app",
    "ui/app/src",
    "ui/app/unit",
    "ui/app/test",
];

/// Fixed leaf package directories required to carry a single-paragraph
/// `<80-word` `AGENTS.md`.
const FIXED_LEAF_AGENTS_DIRS: &[&str] = &["ui/look", "ui/platform"];

/// File extensions forbidden inside `AGENTS.md` prose so charters remain
/// stale-proof.
const FORBIDDEN_AGENTS_EXTENSIONS: &[&str] = &[".rs", ".ts", ".mjs", ".css", ".json", ".html"];

/// Third-party dependency and framework names forbidden inside leaf and
/// aggregate `AGENTS.md` files so charters stay stale-proof.
const FORBIDDEN_AGENTS_DEPENDENCIES: &[&str] = &[
    "@tauri-apps",
    "tauri",
    "webview2",
    "dockview",
    "codemirror",
    "prosemirror",
    "jsdom",
    "esbuild",
    "turso",
    "shiki",
];

/// Runs every check and returns all violations.
#[must_use]
pub(crate) fn all_violations(root: &Path) -> Vec<String> {
    let mut violations = tier_dependency_violations(root);
    violations.extend(marker_violations(root));
    violations.extend(lint_inheritance_violations(root));
    violations.extend(agents_md_violations(root));
    violations.extend(crate::unsafe_allowlist::unsafe_allowlist_violations(root));
    violations.extend(crate::product::product_boundary_violations(root));
    violations.extend(crate::harness_pin::harness_pin_violations(root));
    violations.extend(crate::no_doctests::no_doctests_violations(root));
    violations.extend(crate::debug_spelling::debug_spelling_violations(root));
    violations
}

/// The internal `workshop-*` crates a tiered crate may depend on, or `None`
/// when `name` is not part of the decomposition's crate map.
fn allowed_dependencies(name: &str) -> Option<Vec<&'static str>> {
    let in_tier = |tier: &[&str]| tier.contains(&name);
    let allowed = if name == "workshop-registry" {
        // The proxy slots speak the wire types: the status push-channel
        // slot holds `workshop-protocol`'s `StatusBarUpdate`.
        vec!["workshop-protocol"]
    } else if in_tier(VOCABULARY) {
        Vec::new()
    } else if in_tier(SERVICES) {
        packages(&[VOCABULARY])
    } else if in_tier(FEATURES) {
        packages(&[VOCABULARY, SERVICES])
    } else if in_tier(SERVER) {
        packages(&[VOCABULARY, SERVICES, FEATURES])
    } else {
        return None;
    };
    Some(allowed)
}

/// The package names of the crates in `tiers`, in table order.
fn packages(tiers: &[&[&'static str]]) -> Vec<&'static str> {
    tiers.iter().flat_map(|tier| tier.iter().copied()).collect()
}

/// Checks that tiered `workshop-*` crates depend only on lower tiers.
///
/// A missing manifest is a violation, not a crate to skip.
#[must_use]
fn tier_dependency_violations(root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    for name in [VOCABULARY, SERVICES, FEATURES, SERVER].concat() {
        let Some(allowed) = allowed_dependencies(name) else {
            continue;
        };
        let manifest_path = root.join("crates").join(name).join("Cargo.toml");
        let Ok(text) = fs::read_to_string(&manifest_path) else {
            violations.push(format!(
                "{name}: tiered crate has no manifest at {}",
                manifest_path.display()
            ));
            continue;
        };
        let manifest: toml::Value = match toml::from_str(&text) {
            Ok(manifest) => manifest,
            Err(error) => {
                violations.push(format!(
                    "{}: unparseable manifest: {error}",
                    manifest_path.display()
                ));
                continue;
            }
        };
        for dep in tier_checked_dependencies(&manifest) {
            if dep == name {
                continue; // self dev-dependency for test fixtures
            }
            if !allowed.contains(&dep.as_str()) {
                violations.push(format!(
                    "{name} depends on {dep}, which its tier forbids (allowed: {})",
                    allowed.join(", ")
                ));
            }
        }
    }
    violations
}

/// Collects the `workshop-*` dependencies subject to the tier table.
fn tier_checked_dependencies(manifest: &toml::Value) -> Vec<String> {
    let mut names = Vec::new();
    for (_, table) in crate::manifest::dependency_tables(manifest, &crate::product::DEP_KINDS) {
        for (key, value) in table {
            let package = value
                .get("package")
                .and_then(toml::Value::as_str)
                .unwrap_or(key);
            if package.starts_with("workshop-") && !names.iter().any(|dep| dep == package) {
                names.push(package.to_owned());
            }
        }
    }
    names
}

/// Checks that every workspace crate, unread ones included, inherits
/// `[lints] workspace = true` (which includes `unreachable_pub`) and that
/// the workspace root sets it. A walk that found no crate fails: a crate
/// that was never read cannot be shown to inherit.
#[must_use]
fn lint_inheritance_violations(root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    let root_manifest = root.join("Cargo.toml");
    match fs::read_to_string(&root_manifest)
        .ok()
        .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
    {
        Some(manifest) => {
            let set = manifest
                .get("workspace")
                .and_then(|w| w.get("lints"))
                .and_then(|l| l.get("rust"))
                .and_then(|r| r.get("unreachable_pub"));
            if set.is_none() {
                violations.push(
                    "workspace root does not set `unreachable_pub` in [workspace.lints.rust]"
                        .to_owned(),
                );
            }
        }
        None => violations.push(format!("{}: unparseable manifest", root_manifest.display())),
    }
    let walk = crate::product::workspace_crates(root);
    let dirs: Vec<&PathBuf> = walk
        .crates
        .iter()
        .map(|krate| &krate.dir)
        .chain(&walk.unread)
        .collect();
    if dirs.is_empty() {
        violations.push(format!(
            "{}: the lint inheritance check scanned nothing: no workspace crate was found, \
             so none can be shown to inherit `[lints] workspace = true`",
            root.join("crates").display()
        ));
    }
    for dir in dirs {
        let manifest_path = root.join(dir).join("Cargo.toml");
        let inherits = fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
            .and_then(|manifest| {
                manifest
                    .get("lints")
                    .and_then(|l| l.get("workspace"))
                    .and_then(toml::Value::as_bool)
            })
            .unwrap_or(false);
        if !inherits {
            violations.push(format!(
                "{} does not inherit `[lints] workspace = true`",
                manifest_path.display()
            ));
        }
    }
    violations
}

/// Check that every workspace crate has the `//! ## Invariants` marker.
///
/// A manifest the walk could not read, parse, or find a package name in is
/// reported as itself, not skipped: a crate with no readable name cannot be
/// shown compliant. This check is the one owner of the shared walk's read
/// failures; the product-boundary check shares the walk and leaves them here.
#[must_use]
fn marker_violations(root: &Path) -> Vec<String> {
    let walk = crate::product::workspace_crates(root);
    let mut violations = walk.violations;
    for krate in &walk.crates {
        if !has_marker(&root.join(&krate.dir)) {
            violations.push(format!(
                "{}: src/lib.rs or src/main.rs lacks the `{INVARIANT_MARKER}` marker required \
                 of every workspace crate",
                krate.package
            ));
        }
    }
    violations
}

/// Whether a crate's `lib.rs` or `main.rs` crate docs have the marker.
fn has_marker(dir: &Path) -> bool {
    ["src/lib.rs", "src/main.rs"].iter().any(|candidate| {
        fs::read_to_string(dir.join(candidate)).is_ok_and(|text| text.contains(INVARIANT_MARKER))
    })
}

/// Checks the repository-wide `AGENTS.md` hierarchy:
/// - Root `AGENTS.md` exists and passes prose hygiene and filename-leak checks
///   (exempting `## Verification` CLI commands).
/// - Every aggregate directory in [`AGGREGATE_AGENTS_DIRS`] has an `AGENTS.md`
///   starting with `# <Title>`, an opening prose paragraph strictly under 80
///   words, zero concrete source/asset filename mentions, and zero third-party
///   dependency names.
/// - Every crate directory under `crates/*`, `ui/look`, `ui/platform`, and
///   every area subdirectory of `ui/app/src/`, `ui/app/unit/`, and
///   `ui/app/test/` (excluding `helpers` and `fixtures`) has an `AGENTS.md`
///   starting with `# <dir-name>`, followed by a single paragraph strictly
///   under 80 words, zero concrete source/asset filename mentions, and zero
///   third-party dependency names.
#[must_use]
fn agents_md_violations(root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    check_root_agents_md(root, &mut violations);
    for rel_dir in AGGREGATE_AGENTS_DIRS {
        check_aggregate_agents_md(root, rel_dir, &mut violations);
    }
    for rel_dir in FIXED_LEAF_AGENTS_DIRS {
        let dir = root.join(rel_dir);
        let name = Path::new(rel_dir)
            .file_name()
            .and_then(|os| os.to_str())
            .unwrap_or(rel_dir);
        check_leaf_agents_md(root, &dir, name, &mut violations);
    }
    for (parent_rel, skip) in [
        ("crates", &["target"][..]),
        ("ui/app/src", &[][..]),
        ("ui/app/unit", &[][..]),
        ("ui/app/test", &["fixtures", "helpers"][..]),
    ] {
        check_leaf_parent_dir(root, parent_rel, skip, &mut violations);
    }
    violations
}

fn check_root_agents_md(root: &Path, violations: &mut Vec<String>) {
    let file = root.join("AGENTS.md");
    let rel = slash_path(root, &file);
    let Ok(text) = fs::read_to_string(&file) else {
        violations.push(format!("{rel}: missing or unreadable root AGENTS.md"));
        return;
    };
    if !text.starts_with("# ") {
        violations.push(format!("{rel}: must start with a `# <Title>` heading"));
    }
    check_common_agents_prose(&rel, &text, violations);
    let prose = strip_markdown_section(&text, "## Verification");
    for leaked in leaked_agents_filenames(&prose) {
        violations.push(format!(
            "{rel}: root AGENTS.md prose outside `## Verification` names concrete file or extension `{leaked}`"
        ));
    }
}

fn check_aggregate_agents_md(root: &Path, rel_dir: &str, violations: &mut Vec<String>) {
    let file = root.join(rel_dir).join("AGENTS.md");
    let rel = slash_path(root, &file);
    let Ok(text) = fs::read_to_string(&file) else {
        violations.push(format!("{rel}: missing or unreadable aggregate AGENTS.md"));
        return;
    };
    check_common_agents_prose(&rel, &text, violations);
    for leaked in leaked_agents_filenames(&text) {
        violations.push(format!(
            "{rel}: aggregate AGENTS.md names concrete file or extension `{leaked}`"
        ));
    }
    for dep in leaked_agents_dependencies(&text) {
        violations.push(format!(
            "{rel}: aggregate AGENTS.md names third-party dependency `{dep}`"
        ));
    }
    let blocks = markdown_blocks(&text);
    let Some(heading) = blocks.first().map(String::as_str) else {
        violations.push(format!("{rel}: empty aggregate AGENTS.md"));
        return;
    };
    if heading.contains('\n') || !heading.starts_with("# ") || heading.trim().len() <= 2 {
        violations.push(format!(
            "{rel}: must open with a single `# <Family>` heading line"
        ));
    }
    let Some(summary) = blocks.get(1).map(String::as_str) else {
        violations.push(format!(
            "{rel}: missing opening summary paragraph after heading"
        ));
        return;
    };
    if !is_prose_paragraph(summary) {
        violations.push(format!(
            "{rel}: block after `# <Family>` must be a prose summary paragraph, not a heading or list"
        ));
        return;
    }
    let words = word_count(summary);
    if words == 0 || words >= AGENTS_SUMMARY_WORD_LIMIT {
        violations.push(format!(
            "{rel}: opening summary paragraph has {words} words (must be under {AGENTS_SUMMARY_WORD_LIMIT})"
        ));
    }
}

fn check_leaf_parent_dir(
    root: &Path,
    parent_rel: &str,
    skip: &[&str],
    violations: &mut Vec<String>,
) {
    let parent = root.join(parent_rel);
    let Ok(entries) = fs::read_dir(&parent) else {
        violations.push(format!(
            "{}: missing or unreadable directory for leaf AGENTS.md walk",
            slash_path(root, &parent)
        ));
        return;
    };
    let mut dirs: Vec<(PathBuf, String)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if skip.contains(&name.as_str()) {
            continue;
        }
        dirs.push((path, name));
    }
    dirs.sort_by(|a, b| a.1.cmp(&b.1));
    if dirs.is_empty() {
        violations.push(format!(
            "{}: found no leaf subdirectories to check for AGENTS.md",
            slash_path(root, &parent)
        ));
        return;
    }
    for (dir, name) in dirs {
        check_leaf_agents_md(root, &dir, &name, violations);
    }
}

fn check_leaf_agents_md(
    root: &Path,
    dir: &Path,
    expected_name: &str,
    violations: &mut Vec<String>,
) {
    let file = dir.join("AGENTS.md");
    let rel = slash_path(root, &file);
    let Ok(text) = fs::read_to_string(&file) else {
        violations.push(format!("{rel}: missing or unreadable leaf AGENTS.md"));
        return;
    };
    check_common_agents_prose(&rel, &text, violations);
    let blocks = markdown_blocks(&text);
    let expected_heading = format!("# {expected_name}");
    match blocks.first().map(String::as_str) {
        Some(heading) if heading.trim() == expected_heading => {}
        _ => violations.push(format!("{rel}: must start with `{expected_heading}`")),
    }
    if blocks.len() != 2 {
        violations.push(format!(
            "{rel}: leaf AGENTS.md must contain `{expected_heading}` and exactly one paragraph \
             (found {} blocks)",
            blocks.len()
        ));
    }
    if let Some(paragraph) = blocks.get(1).map(String::as_str) {
        if !is_prose_paragraph(paragraph) {
            violations.push(format!(
                "{rel}: leaf body must be a plain prose paragraph, not a heading or list"
            ));
        }
        let words = word_count(paragraph);
        if words == 0 || words >= AGENTS_SUMMARY_WORD_LIMIT {
            violations.push(format!(
                "{rel}: paragraph has {words} words (must be under {AGENTS_SUMMARY_WORD_LIMIT})"
            ));
        }
    }
    for leaked in leaked_agents_filenames(&text) {
        violations.push(format!(
            "{rel}: leaf AGENTS.md names concrete file or extension `{leaked}`"
        ));
    }
    for dep in leaked_agents_dependencies(&text) {
        violations.push(format!(
            "{rel}: leaf AGENTS.md names third-party dependency `{dep}`"
        ));
    }
}

fn check_common_agents_prose(rel: &str, text: &str, violations: &mut Vec<String>) {
    if text.contains('\u{2014}') {
        violations.push(format!("{rel}: contains forbidden em-dash"));
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("c:\\")
        || lower.contains("c:/")
        || lower.contains("\\users\\")
        || lower.contains("/users/")
    {
        violations.push(format!("{rel}: contains workstation filesystem path"));
    }
}

fn markdown_blocks(text: &str) -> Vec<String> {
    let normalized = text.replace("\r\n", "\n");
    normalized
        .trim()
        .split("\n\n")
        .map(str::trim)
        .filter(|block| !block.is_empty())
        .map(str::to_owned)
        .collect()
}

fn is_prose_paragraph(block: &str) -> bool {
    let trimmed = block.trim_start();
    !trimmed.starts_with('#')
        && !trimmed.starts_with("- ")
        && !trimmed.starts_with("* ")
        && !trimmed.starts_with("```")
}

fn word_count(block: &str) -> usize {
    block.split_whitespace().count()
}

fn strip_markdown_section(text: &str, heading_prefix: &str) -> String {
    let mut out = Vec::new();
    let mut skipping = false;
    for line in text.lines() {
        if line.starts_with("## ") {
            skipping = line.trim() == heading_prefix;
        }
        if !skipping {
            out.push(line);
        }
    }
    out.join("\n")
}

fn leaked_agents_filenames(text: &str) -> Vec<String> {
    let mut leaked = Vec::new();
    for raw in
        text.split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/')))
    {
        let candidate = raw.trim_end_matches('.');
        if candidate.is_empty() {
            continue;
        }
        let lower = candidate.to_ascii_lowercase();
        if FORBIDDEN_AGENTS_EXTENSIONS
            .iter()
            .any(|ext| lower.ends_with(ext))
            && !leaked.iter().any(|seen| seen == candidate)
        {
            leaked.push(candidate.to_owned());
        }
    }
    leaked
}

fn leaked_agents_dependencies(text: &str) -> Vec<String> {
    let mut leaked = Vec::new();
    for raw in text.split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '@' | '-' | '_')))
    {
        let candidate = raw.trim_matches(|ch: char| matches!(ch, '-' | '_'));
        if candidate.is_empty() {
            continue;
        }
        let lower = candidate.to_ascii_lowercase();
        if FORBIDDEN_AGENTS_DEPENDENCIES.contains(&lower.as_str())
            && !leaked
                .iter()
                .any(|seen: &String| seen.eq_ignore_ascii_case(candidate))
        {
            leaked.push(candidate.to_owned());
        }
    }
    leaked
}

/// A file's path relative to the workspace root with `/` separators, so
/// the allowlist and the violations read the same on every platform.
///
/// A component that is not valid UTF-8 is rendered lossily rather than
/// dropped: dropping it would shorten the path and could make it match an
/// allowlist entry, exempting a file the rule should report.
pub(crate) fn slash_path(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Every `.rs` file under `dir`, recursively.
pub(crate) fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_rust_files(dir, &mut files);
    files
}

fn collect_rust_files(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if entry.file_name() != "target" {
                collect_rust_files(&path, files);
            }
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
}

#[cfg(test)]
#[path = "tidy-tests.rs"]
mod tests;
