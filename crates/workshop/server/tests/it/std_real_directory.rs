//! The `std` file tools over a real directory, mounted with
//! `RealBackend::rooted`: the acceptance flow a coding agent follows. List
//! the directory, find a word with Grep, see an oversized full read refused,
//! and read a window around the line Grep found. Then the tools that change
//! files: Write makes a file under a directory that is absent, StrReplace
//! edits it, and Delete removes it, and the real directory holds each change.

use std::sync::atomic::{AtomicUsize, Ordering};

use runvil_host::vfs::{RealBackend, VfsRef};
use runvil_types::{ModelDescriptor, ModelId, ToolCall, ToolReplyPart};
use serde_json::{Value, json};
use workshop_tools::Tools;

/// The file the flow runs over.
const FILE: &str = "big.txt";

/// How many lines the file has.
const LINES: usize = 5000;

/// The line that holds the word Grep finds.
const NEEDLE_LINE: usize = 3000;

/// The word only that line holds.
const NEEDLE: &str = "needleword";

/// Counts the directories this process has made, so two tests never share
/// one.
static DIRECTORIES: AtomicUsize = AtomicUsize::new(0);

/// A directory named from the test, the process id, and a counter, holding
/// the file the flow reads.
#[expect(
    clippy::expect_used,
    reason = "test helpers fail by panicking with the invariant named"
)]
fn seeded_directory() -> tempfile::TempDir {
    let name = format!(
        "std-real-directory-{}-{}-",
        std::process::id(),
        DIRECTORIES.fetch_add(1, Ordering::Relaxed)
    );
    let directory = tempfile::Builder::new()
        .prefix(&name)
        .tempdir()
        .expect("a temporary directory is made");
    let mut text = String::new();
    for number in 1..=LINES {
        if number == NEEDLE_LINE {
            text.push_str(NEEDLE);
            text.push_str(&"x".repeat(40 - NEEDLE.len()));
        } else {
            text.push_str(&"x".repeat(40));
        }
        text.push('\n');
    }
    std::fs::write(directory.path().join(FILE), text).expect("the file is written");
    directory
}

#[expect(
    clippy::expect_used,
    reason = "test helpers fail by panicking with the invariant named"
)]
async fn call(tools: &Tools, wire_name: &str, args: Value) -> String {
    let model = ModelDescriptor::new(
        ModelId::new("test", "chat").expect("model id"),
        "Test",
        None,
        None,
    );
    let request = ToolCall::from_parts("call-1", wire_name, args).expect("valid tool call");
    let reply = tools.call(&model, &request).await;
    assert!(!reply.is_error, "{wire_name}: {reply:?}");
    let [ToolReplyPart::Text { text }] = reply.content.as_slice() else {
        panic!("expected one text result: {reply:?}");
    };
    text.clone()
}

#[tokio::test]
async fn list_find_read_a_window_and_read_the_next_one_by_the_trailer_offset() {
    let directory = seeded_directory();
    let backend = RealBackend::rooted(directory.path()).expect("the directory mounts");
    let vfs = VfsRef::builder().mount("/", backend).build();
    let tools = Tools::new(None, json!({}), vfs, None).expect("Plugins load");

    let listing = call(&tools, "ListDir", json!({ "target_directory": "/" })).await;
    assert_eq!(listing, format!("/\n  - {FILE}"));

    let found = call(&tools, "Grep", json!({ "pattern": NEEDLE })).await;
    let expected_line = format!("  {NEEDLE_LINE}:{NEEDLE}{}", "x".repeat(40 - NEEDLE.len()));
    assert_eq!(found, format!("/{FILE}\n{expected_line}"));

    let path = format!("/{FILE}");
    let full = call(&tools, "Read", json!({ "path": path })).await;
    assert!(
        full.starts_with(
            "Requested content exceeds maximum allowed characters (100000 characters)."
        ),
        "an oversized full read is refused: {full}"
    );

    let offset = NEEDLE_LINE - 5;
    let slice = call(
        &tools,
        "Read",
        json!({ "path": path, "offset": offset, "limit": 10 }),
    )
    .await;
    assert!(
        slice.starts_with(&format!("... {} lines not shown ...\n", offset - 1)),
        "the slice opens with the omitted-lines marker: {slice}"
    );
    assert!(
        slice.contains(&format!("  {NEEDLE_LINE}|{NEEDLE}")),
        "the slice holds the line Grep found"
    );
    assert!(
        slice.ends_with(" lines not shown ..."),
        "the slice ends with the omitted-lines marker: {slice}"
    );
}

/// The file the change flow makes, under a directory the seeded one lacks.
const NOTE: &str = "/notes/todo.md";

#[tokio::test]
async fn write_makes_a_file_str_replace_edits_it_and_delete_removes_it() {
    let directory = seeded_directory();
    let backend = RealBackend::rooted(directory.path()).expect("the directory mounts");
    let vfs = VfsRef::builder().mount("/", backend).build();
    let tools = Tools::new(None, json!({}), vfs, None).expect("Plugins load");
    let note = directory.path().join("notes").join("todo.md");
    let on_disk = || std::fs::read_to_string(&note).expect("the real file is read");

    let written = call(
        &tools,
        "Write",
        json!({ "path": NOTE, "contents": "alpha\nbeta\n" }),
    )
    .await;
    assert_eq!(written, "Wrote 11 bytes.");
    assert_eq!(
        on_disk(),
        "alpha\nbeta\n",
        "Write makes the file and the directory on the way to it"
    );

    let edited = call(
        &tools,
        "StrReplace",
        json!({ "path": NOTE, "old_string": "beta", "new_string": "BETA" }),
    )
    .await;
    assert_eq!(edited, "Made 1 replacement.");
    assert_eq!(
        on_disk(),
        "alpha\nBETA\n",
        "StrReplace changes the one text"
    );

    let read = call(&tools, "Read", json!({ "path": NOTE })).await;
    assert_eq!(read, "alpha\nBETA\n");

    let deleted = call(&tools, "Delete", json!({ "path": NOTE })).await;
    assert_eq!(deleted, "Deleted the file.");
    assert!(!note.exists(), "Delete removes the file");
    assert!(
        directory.path().join("notes").is_dir(),
        "the directory Write made stays"
    );
    assert!(
        directory.path().join(FILE).is_file(),
        "the seeded file is left alone"
    );
}
