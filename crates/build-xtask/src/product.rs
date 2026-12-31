//! Product-boundary check: the dependency matrix between the crates this
//! workspace holds under `crates/*`.
//!
//! Every workspace crate is classified by package name into a family:
//! Workshop crates (`workshop` and `workshop-*`), build crates
//! (`build-*`), and unaffiliated crates, which are all the rest. Its
//! dependencies of every kind (normal, dev, build, and target-specific)
//! are checked against the matrix:
//!
//! - Desktop-app boundary: the `workshop` desktop app may depend on no
//!   workshop crate except `workshop-server-api`, and `workshop-server-api`
//!   on none except `workshop-server`. A crate's dependency on itself is
//!   not an edge.
//! - Workshop family boundary: only `workshop` and `workshop-*` crates may
//!   depend on `workshop` or `workshop-*` crates; `build-*` and unaffiliated
//!   crates depend on zero workshop crates.
//! - Build-tooling runtime boundary: `build-*` crates are build and workspace
//!   tooling and may not enter normal runtime `[dependencies]` of non-build
//!   crates (`[build-dependencies]` such as `workshop-server -> build-ui`
//!   are allowed).
//!
//! Crates from other repositories are outside the matrix: it classifies
//! and binds only workspace members. The crates that come from
//! runvil-core are checked by `harness_pin` instead.

use std::fs;
use std::path::{Path, PathBuf};

/// The dependency tables cargo recognizes, directly and under `[target]`.
pub(crate) const DEP_KINDS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
const RUNTIME_KINDS: [&str; 1] = ["dependencies"];

/// The product family a package name belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Workshop,
    Build,
    /// Named after no product family; may not depend on Workshop crates.
    Unaffiliated,
}

/// Classifies a package name into its product family.
fn family(package: &str) -> Family {
    if package == "workshop" || package.starts_with("workshop-") {
        Family::Workshop
    } else if package.starts_with("build-") {
        Family::Build
    } else {
        Family::Unaffiliated
    }
}

/// A workspace crate: its package name, its manifest directory relative to
/// the workspace root (`crates/<name>`), its parsed manifest, and its
/// dependency package names.
pub(crate) struct CrateInfo {
    pub(crate) package: String,
    pub(crate) dir: PathBuf,
    pub(crate) manifest: toml::Value,
    deps: Vec<String>,
    runtime_deps: Vec<String>,
}

/// Every crate under `crates/*`, as the one enumeration the architecture
/// checks share.
pub(crate) struct CrateWalk {
    /// The crates whose manifests named a package.
    pub(crate) crates: Vec<CrateInfo>,
    /// Crate directories, relative to the workspace root, whose manifest
    /// could not be read, parsed, or named. A crate that cannot be read
    /// cannot be shown exempt, so the checks that bind by package name
    /// bind these too.
    pub(crate) unread: Vec<PathBuf>,
    /// Every read failure, in walk order.
    pub(crate) violations: Vec<String>,
}

/// Checks every workspace manifest against the product-boundary matrix.
///
/// The walk's read failures belong to `tidy::marker_violations`, the one
/// owner: both checks share the walk, so reporting them here too would
/// name every unreadable manifest twice in `tidy::all_violations`.
#[must_use]
pub(crate) fn product_boundary_violations(root: &Path) -> Vec<String> {
    let CrateWalk { crates, .. } = workspace_crates(root);
    let mut violations = Vec::new();
    for package in &crates {
        for dep_name in &package.deps {
            // Only workspace members are bound by the matrix; a crates.io
            // package that happens to start with a product prefix is not.
            let Some(dep) = crates.iter().find(|krate| &krate.package == dep_name) else {
                continue;
            };
            if let Some(reason) = boundary_breach(package, dep) {
                violations.push(format!(
                    "{} depends on {}: {reason}",
                    package.package, dep.package
                ));
            }
        }
    }
    violations
}

/// The desktop app crate, bound by the desktop-app boundary rule.
const DESKTOP: &str = "workshop";
/// The server's re-export facade: the one workshop crate the desktop app
/// may name.
const SERVER_API: &str = "workshop-server-api";
/// The server crate: the one workshop crate the facade may name.
const SERVER: &str = "workshop-server";

/// The reason a dependency from `package` to `dep` breaches the matrix,
/// or `None` when the edge is legal.
fn boundary_breach(package: &CrateInfo, dep: &CrateInfo) -> Option<String> {
    let pkg_family = family(&package.package);
    let dep_family = family(&dep.package);
    if dep_family == Family::Workshop && pkg_family != Family::Workshop {
        return Some("only workshop crates may depend on workshop or workshop-* crates".to_owned());
    }
    if dep_family == Family::Build
        && pkg_family != Family::Build
        && package.runtime_deps.iter().any(|name| name == &dep.package)
    {
        return Some(
            "build-* crates are build tooling and may not enter normal runtime dependencies"
                .to_owned(),
        );
    }
    if let Some(face) = desktop_boundary_face(&package.package)
        && dep_family == Family::Workshop
        && dep.package != face
        && dep.package != package.package
    {
        return Some(format!(
            "on the desktop-app boundary, {} may depend on workshop crates only through {face}",
            package.package
        ));
    }
    None
}

/// The one workshop crate a crate on the desktop-app boundary may name, or
/// `None` for a crate the boundary does not bind.
fn desktop_boundary_face(package: &str) -> Option<&'static str> {
    match package {
        DESKTOP => Some(SERVER_API),
        SERVER_API => Some(SERVER),
        _ => None,
    }
}

/// Every workspace crate's package name, manifest directory (`crates/<name>`),
/// parsed manifest, and dependency package names, plus the directories and
/// violations for manifests that could not be read or parsed.
pub(crate) fn workspace_crates(root: &Path) -> CrateWalk {
    let mut walk = CrateWalk {
        crates: Vec::new(),
        unread: Vec::new(),
        violations: Vec::new(),
    };
    let crates_dir = root.join("crates");
    let entries = match fs::read_dir(&crates_dir) {
        Ok(entries) => entries,
        Err(error) => {
            walk.violations.push(format!(
                "{}: unreadable crates directory: {error}",
                crates_dir.display()
            ));
            return walk;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                walk.violations.push(format!(
                    "{}: unreadable directory entry: {error}",
                    crates_dir.display()
                ));
                continue;
            }
        };
        let sub = entry.path();
        if sub.is_dir() && sub.join("Cargo.toml").exists() {
            read_crate(root, &sub, &mut walk);
        }
    }
    walk
}

/// Reads one crate's manifest into the walk; a failure names the crate in
/// `unread` and the failure mode in `violations`.
fn read_crate(root: &Path, dir: &Path, walk: &mut CrateWalk) {
    let relative = dir.strip_prefix(root).unwrap_or(dir).to_path_buf();
    let manifest_path = dir.join("Cargo.toml");
    let text = match fs::read_to_string(&manifest_path) {
        Ok(text) => text,
        Err(error) => {
            walk.unread.push(relative);
            walk.violations.push(format!(
                "{}: unreadable manifest: {error}",
                manifest_path.display()
            ));
            return;
        }
    };
    let manifest = match toml::from_str::<toml::Value>(&text) {
        Ok(manifest) => manifest,
        Err(error) => {
            walk.unread.push(relative);
            walk.violations.push(format!(
                "{}: unparseable manifest: {error}",
                manifest_path.display()
            ));
            return;
        }
    };
    let Some(package) = manifest
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(toml::Value::as_str)
    else {
        walk.unread.push(relative);
        walk.violations.push(format!(
            "{}: manifest has no package name",
            manifest_path.display()
        ));
        return;
    };
    let deps = manifest_dependencies(&manifest, &DEP_KINDS);
    let runtime_deps = manifest_dependencies(&manifest, &RUNTIME_KINDS);
    walk.crates.push(CrateInfo {
        package: package.to_owned(),
        dir: relative,
        manifest,
        deps,
        runtime_deps,
    });
}

/// Every dependency package name declared in `manifest` across `kinds`
/// (directly and under `[target]`), resolving `package` renames.
fn manifest_dependencies(manifest: &toml::Value, kinds: &[&str]) -> Vec<String> {
    let mut names = Vec::new();
    for (_, table) in crate::manifest::dependency_tables(manifest, kinds) {
        collect_deps(table, &mut names);
    }
    names
}

fn collect_deps(table: &toml::map::Map<String, toml::Value>, names: &mut Vec<String>) {
    for (key, value) in table {
        let package = value
            .get("package")
            .and_then(toml::Value::as_str)
            .unwrap_or(key);
        if !names.iter().any(|name| name == package) {
            names.push(package.to_owned());
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;
