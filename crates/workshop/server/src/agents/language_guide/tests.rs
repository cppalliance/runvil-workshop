//! Mapping local directories read-only into a run's VFS while leaving
//! the in-memory root writable.

use std::error::Error;
use std::path::Path;

use runvil_host::vfs::{Access, FileType, Origin, VfsError, VfsRef};
use serde_json::json;
use workshop_support::MountConfig;

use crate::agents::mounted as mount_configs;
use crate::agents::tests::{BASHKIT_LIBRARY, STD_LIBRARY, call, tools_for};
#[cfg(windows)]
use crate::agents::{C_DRIVE_MOUNT, C_DRIVE_SOURCE};

type Outcome = Result<(), Box<dyn Error>>;

const MOUNT: &str = "/_runvil/test";
const PAGE: &str = "hello.md";
const TEXT: &str = "# Hello from a local page\n";

const OTHER_MOUNT: &str = "/c";
const OTHER_PAGE: &str = "other.md";
const OTHER_TEXT: &str = "# Hello from another page\n";

fn dir_with_file(name: &str, text: &str) -> Result<tempfile::TempDir, Box<dyn Error>> {
    let directory = tempfile::tempdir().map_err(|e| format!("create a temp dir: {e}"))?;
    let page = directory.path().join(name);
    std::fs::write(&page, text).map_err(|e| format!("write {}: {e}", page.display()))?;
    Ok(directory)
}

fn mounted_all(entries: &[(&str, &Path)]) -> VfsRef {
    let configs = entries
        .iter()
        .map(|&(at, source)| MountConfig {
            source: source.to_path_buf(),
            at: at.to_owned(),
        })
        .collect::<Vec<_>>();
    mount_configs(&configs)
}

fn mounted(source: &Path) -> VfsRef {
    mounted_all(&[(MOUNT, source)])
}

fn list_names(access: &Access, path: &str) -> Result<Vec<String>, VfsError> {
    Ok(access.list(path)?.into_iter().map(|e| e.name).collect())
}

#[track_caller]
fn assert_read_only(access: &Access, path: &str, bytes: &[u8]) {
    let written = access.write(path, bytes);
    assert!(
        matches!(written, Err(VfsError::ReadOnly { .. })),
        "{path}: {written:?}"
    );
}

fn assert_dir_unchanged(dir: &Path) -> Outcome {
    let page = dir.join(PAGE);
    let text =
        std::fs::read_to_string(&page).map_err(|e| format!("read {}: {e}", page.display()))?;
    assert_eq!(text, TEXT, "the page is as it was");
    assert!(!dir.join("new.md").exists());
    Ok(())
}

#[test]
fn a_page_of_the_directory_reads_through_the_mapping() -> Outcome {
    let directory = dir_with_file(PAGE, TEXT)?;
    let access = mounted(directory.path()).acquire(Origin::new("local mapping test"))?;

    assert_eq!(access.read_string(&format!("{MOUNT}/{PAGE}"))?, TEXT);
    assert_eq!(list_names(&access, MOUNT)?, [PAGE]);
    Ok(())
}

#[test]
fn listing_down_from_the_root_reaches_the_directory() -> Outcome {
    let directory = dir_with_file(PAGE, TEXT)?;
    let access = mounted(directory.path()).acquire(Origin::new("local mapping test"))?;

    assert_eq!(list_names(&access, "/")?, ["_runvil"]);
    assert_eq!(list_names(&access, "/_runvil")?, ["test"]);
    assert_eq!(list_names(&access, MOUNT)?, [PAGE]);
    assert_eq!(access.stat("/_runvil")?.file_type, FileType::Directory);
    Ok(())
}

#[test]
fn the_mapping_refuses_a_write_and_leaves_the_page_alone() -> Outcome {
    let directory = dir_with_file(PAGE, TEXT)?;
    let access = mounted(directory.path()).acquire(Origin::new("local mapping test"))?;

    assert_read_only(&access, &format!("{MOUNT}/new.md"), b"new");
    assert_read_only(&access, &format!("{MOUNT}/{PAGE}"), b"changed");
    assert_dir_unchanged(directory.path())
}

#[test]
fn the_in_memory_root_stays_writable_beside_the_mapping() -> Outcome {
    let directory = dir_with_file(PAGE, TEXT)?;
    let access = mounted(directory.path()).acquire(Origin::new("local mapping test"))?;

    access.write("/scratch.txt", b"kept")?;
    assert_eq!(access.read_string("/scratch.txt")?, "kept");
    Ok(())
}

#[test]
fn a_directory_that_cannot_be_mapped_leaves_the_run_its_root() -> Outcome {
    let directory = dir_with_file(PAGE, TEXT)?;
    let missing = directory.path().join("no-such-directory");
    let access = mounted(&missing).acquire(Origin::new("local mapping test"))?;

    assert!(!access.exists(MOUNT)?, "nothing is mapped");
    access.write("/scratch.txt", b"kept")?;
    assert_eq!(access.read_string("/scratch.txt")?, "kept");
    Ok(())
}

#[test]
fn two_directories_mapped_one_after_the_other_are_both_visible() -> Outcome {
    let first = dir_with_file(PAGE, TEXT)?;
    let second = dir_with_file(OTHER_PAGE, OTHER_TEXT)?;
    let access = mounted_all(&[(MOUNT, first.path()), (OTHER_MOUNT, second.path())])
        .acquire(Origin::new("two mappings test"))?;

    assert_eq!(access.read_string(&format!("{MOUNT}/{PAGE}"))?, TEXT);
    assert_eq!(
        access.read_string(&format!("{OTHER_MOUNT}/{OTHER_PAGE}"))?,
        OTHER_TEXT
    );
    assert_eq!(list_names(&access, "/")?, ["_runvil", "c"]);
    assert_read_only(&access, &format!("{OTHER_MOUNT}/new.md"), b"new");
    access.write("/scratch.txt", b"kept")?;
    assert_eq!(access.read_string("/scratch.txt")?, "kept");
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_drives_root_maps_read_only_like_any_directory() -> Outcome {
    let root = Path::new(C_DRIVE_SOURCE);
    if !root.is_dir() {
        return Ok(());
    }
    let access = mounted_all(&[(C_DRIVE_MOUNT, root)]).acquire(Origin::new("drive root test"))?;
    assert_eq!(access.stat(C_DRIVE_MOUNT)?.file_type, FileType::Directory);
    assert_ne!(access.list(C_DRIVE_MOUNT)?, []);
    assert_read_only(&access, &format!("{C_DRIVE_MOUNT}/runvil-test.tmp"), b"x");
    Ok(())
}

#[tokio::test]
async fn the_file_tools_list_and_read_the_mapped_directory() -> Outcome {
    let directory = dir_with_file(PAGE, TEXT)?;
    let (_plugins, tools) = tools_for(
        "sees-the-mapping",
        &[STD_LIBRARY],
        mounted(directory.path()),
    );
    let listing = call(&tools, "ListDir", json!({"target_directory": "/_runvil"})).await?;
    assert!(listing.contains("  - test/"), "{listing}");
    let page = call(&tools, "Read", json!({"path": format!("{MOUNT}/{PAGE}")})).await?;
    assert_eq!(page, TEXT);
    Ok(())
}

#[tokio::test]
async fn the_file_tools_change_nothing_under_the_mapping() -> Outcome {
    let directory = dir_with_file(PAGE, TEXT)?;
    let (_plugins, tools) = tools_for(
        "changes-the-mapping",
        &[STD_LIBRARY],
        mounted(directory.path()),
    );
    for (name, args) in [
        (
            "Write",
            json!({"path": format!("{MOUNT}/new.md"), "contents":"new"}),
        ),
        (
            "StrReplace",
            json!({"path": format!("{MOUNT}/{PAGE}"), "old_string":"Hello", "new_string":"Goodbye"}),
        ),
        ("Delete", json!({"path": format!("{MOUNT}/{PAGE}")})),
    ] {
        let path = args["path"].as_str().expect("file path").to_owned();
        // The std Pack returns a read-only refusal as model-visible text.
        let refusal = call(&tools, name, args).await?;
        assert_eq!(
            refusal,
            format!("{path} is served read-only and cannot change"),
            "{name}"
        );
        assert_dir_unchanged(directory.path())?;
    }
    Ok(())
}

#[tokio::test]
async fn the_shell_changes_nothing_under_the_mapping_and_writes_beside_it() -> Outcome {
    let directory = dir_with_file(PAGE, TEXT)?;
    let vfs = mounted(directory.path());
    let (_plugins, tools) = tools_for("shells-into-the-mapping", &[BASHKIT_LIBRARY], vfs.clone());
    let text = call(&tools, "Shell", json!({
        "command": "echo new > /_runvil/test/new.md; echo \"write $?\"; rm /_runvil/test/hello.md; echo \"remove $?\"; echo kept > /scratch.txt; cat /scratch.txt"
    })).await?;
    assert!(text.contains("```\nwrite 1\nremove 1\nkept\n"), "{text}");
    for path in ["/_runvil/test/new.md", "/_runvil/test/hello.md"] {
        assert!(
            text.contains(&format!("{path} is served read-only and cannot change\n")),
            "{text}"
        );
    }
    assert_dir_unchanged(directory.path())?;
    assert_eq!(
        vfs.acquire(Origin::new("check"))?
            .read_string("/scratch.txt")?,
        "kept\n"
    );
    Ok(())
}

#[tokio::test]
async fn the_shell_reads_two_directories_mapped_into_its_run() -> Outcome {
    let first = dir_with_file(PAGE, TEXT)?;
    let second = dir_with_file(OTHER_PAGE, OTHER_TEXT)?;
    let vfs = mounted_all(&[(MOUNT, first.path()), (OTHER_MOUNT, second.path())]);
    let (_plugins, tools) = tools_for("shells-over-the-mappings", &[BASHKIT_LIBRARY], vfs);
    let text = call(
        &tools,
        "Shell",
        json!({
            "command": "ls /; cat /c/other.md /_runvil/test/hello.md"
        }),
    )
    .await?;
    assert!(
        text.contains(
            "Exit code: 0\n\nCommand output:\n\n```\n_runvil\nc\n# Hello from another page\n\
             # Hello from a local page\n```"
        ),
        "{text}"
    );
    Ok(())
}
