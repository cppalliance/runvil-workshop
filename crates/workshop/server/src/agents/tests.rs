//! Chat Plugin loading, direct tool calls, MCP settings and session lifetime.

use std::env::consts::{DLL_EXTENSION, DLL_PREFIX, DLL_SUFFIX};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use runvil_host::vfs::{Origin, VfsError, VfsRef};
use runvil_host::{PluginReport, PluginSet, PluginSource};
use runvil_types::{ErrorCode, ErrorFact, ModelDescriptor, ModelId, ToolCall, ToolReplyPart};
use serde_json::{Value, json};
use workshop_agents::{ChatEvent, Conversation, ConversationId, SessionState};
use workshop_registry::Registry;
use workshop_support::MountConfig;
use workshop_tools::Tools;

use super::{
    AgentSessions, DiscardRefusal, PluginListing, list_plugin_dir, mounted, read_mcp_servers,
    run_vfs,
};
use crate::app::test_helpers::{config_for, state_for};

#[path = "bindings-tests.rs"]
mod bindings;
#[path = "language_guide/tests.rs"]
mod language_guide;
#[path = "status-tests.rs"]
mod status;

static PLUGIN_DIRS: AtomicUsize = AtomicUsize::new(0);
const STD_LIBRARY: &str = "plugin_std";
const BASHKIT_LIBRARY: &str = "plugin_bashkit";
const WEB_LIBRARY: &str = "plugin_web";
const DEADLINE: Duration = Duration::from_secs(10);

fn model() -> ModelDescriptor {
    ModelDescriptor::new(
        ModelId::new("openai", "team/model").expect("model id"),
        "Test",
        None,
        None,
    )
}

/// Exercise the same wire-name routing and file policy as a model call.
async fn call(tools: &Tools, name: &str, arguments: Value) -> Result<String, String> {
    let request = ToolCall::from_parts("call-1", name, arguments).expect("valid tool request");
    let result = tokio::time::timeout(DEADLINE, tools.call(&model(), &request))
        .await
        .expect("tool answers in time");
    assert_eq!(result.call_id, request.id);
    let [ToolReplyPart::Text { text }] = result.content.as_slice() else {
        panic!("{name} expected one text result: {result:?}");
    };
    if result.is_error {
        Err(text.clone())
    } else {
        Ok(text.clone())
    }
}

async fn names(tools: &Tools) -> Vec<String> {
    tokio::time::timeout(DEADLINE, tools.render(&model()))
        .await
        .expect("tools render in time")
        .expect("tool catalog")
        .into_iter()
        .map(|tool| tool.name)
        .collect()
}

fn report_for(dir: &Path) -> PluginReport {
    let (_, reports) = PluginSet::builder().with_plugin_dir(dir).build();
    let [report] = reports.try_into().expect("one directory report");
    report
}

fn mcp_file(text: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let path = dir.path().join("mcp.json");
    std::fs::write(&path, text).expect("write fixture");
    (dir, path)
}

fn library_file(library: &str) -> String {
    format!("{DLL_PREFIX}{library}{DLL_SUFFIX}")
}

fn plugin_dir_with(test: &str, libraries: &[&str]) -> tempfile::TempDir {
    let prefix = format!(
        "{test}-{}-{}-",
        std::process::id(),
        PLUGIN_DIRS.fetch_add(1, Ordering::Relaxed)
    );
    let dir = tempfile::Builder::new()
        .prefix(&prefix)
        .tempdir()
        .expect("a temporary directory is made");
    let exe = std::env::current_exe().expect("the test executable has a path");
    let built = exe.parent().expect("the test executable has a directory");
    for library in libraries {
        let file = library_file(library);
        std::fs::copy(built.join(&file), dir.path().join(&file))
            .expect("the Plugin's library is copied");
    }
    dir
}

fn tools_for(test: &str, libraries: &[&str], files: VfsRef) -> (tempfile::TempDir, Tools) {
    let directory = plugin_dir_with(test, libraries);
    let tools = Tools::new(Some(directory.path()), json!({}), files, None).expect("Plugins load");
    (directory, tools)
}

#[tokio::test]
async fn each_shipped_plugin_contributes_its_model_tools() {
    let bare = Tools::new(None, json!({}), run_vfs(&[]), None).expect("linked Plugins load");
    let linked = names(&bare).await;
    for expected in [
        "rag_create",
        "rag_add",
        "rag_query",
        "rag_remove",
        "rag_clear",
        "exec_command",
        "write_stdin",
    ] {
        assert!(
            linked.iter().any(|wire| wire == expected),
            "linked Plugins: {linked:?}"
        );
    }
    assert!(
        call(&bare, "Read", json!({"path": "/notes.md"}))
            .await
            .is_err()
    );

    for (library, expected) in [
        (
            STD_LIBRARY,
            &["Read", "ListDir", "Grep", "Write", "StrReplace", "Delete"][..],
        ),
        (BASHKIT_LIBRARY, &["Shell"][..]),
        (WEB_LIBRARY, &["web_fetch", "web_search"][..]),
    ] {
        let (_dir, tools) = tools_for("shipped", &[library], run_vfs(&[]));
        let rendered = names(&tools).await;
        for name in expected {
            assert!(
                rendered.iter().any(|wire| wire == name),
                "{library}: {rendered:?}"
            );
        }
    }
}

async fn mcp(Json(request): Json<Value>) -> Response {
    let result = match request["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": request["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "local", "version": "1"}
        }),
        Some("notifications/initialized") => return StatusCode::ACCEPTED.into_response(),
        Some("tools/list") => json!({
            "tools":[{"name":"lookup", "description":"Lookup", "inputSchema":{"type":"object"}}]
        }),
        Some("tools/call") => {
            assert_eq!(request["params"]["name"], "lookup");
            json!({"content":[{"type":"text","text":"local result"}]})
        }
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    Json(json!({"jsonrpc":"2.0", "id":request["id"], "result":result})).into_response()
}

#[tokio::test]
async fn the_server_snapshots_mcp_settings_and_each_namespace_reaches_the_model() {
    // The MCP Plugin requires a distinct destination for each namespace.
    let (addr, _task) = workshop_support::fixtures::serve(
        Router::new()
            .route("/docs", post(mcp))
            .route("/search", post(mcp)),
    )
    .await;
    let document = json!({
        "inputs": [],
        "mcpServers": {
            "docs": {"url":format!("http://{addr}/docs")},
            "search": {"url":format!("http://{addr}/search")}
        }
    });
    let (dir, path) = mcp_file(&document.to_string());
    let mut config = config_for(dir.path());
    config.agents.mcp = Some(path.clone());
    let sessions = AgentSessions::new(&config, Registry::new());
    std::fs::write(path, "{}").expect("change the fixture after startup");
    let inner = &sessions.inner;
    assert_eq!(inner.mcp_servers, document["mcpServers"]);
    let tools = Tools::new(
        inner.plugins.as_deref(),
        inner.mcp_servers.clone(),
        run_vfs(&inner.mounts),
        None,
    )
    .expect("linked MCP Plugin loads");
    let mut rendered: Vec<String> = names(&tools)
        .await
        .into_iter()
        .filter(|name| name.starts_with("mcp_"))
        .collect();
    rendered.sort();
    assert_eq!(rendered, ["mcp_docs__lookup", "mcp_search__lookup"]);
    let text = call(&tools, &rendered[0], json!({}))
        .await
        .expect("MCP lookup succeeds");
    assert_eq!(
        serde_json::from_str::<Value>(&text).expect("external output is quoted"),
        json!({"untrusted_tool_output":"local result"})
    );
}

#[test]
fn the_linked_mcp_plugin_requires_an_object_of_servers() {
    for value in [
        json!([]),
        json!("invalid"),
        json!(42),
        json!(true),
        json!(false),
        Value::Null,
    ] {
        let error = Tools::new(None, value, run_vfs(&[]), None).expect_err("not a server map");
        assert_eq!(error, "mcpServers must be an object");
    }
}

#[test]
fn a_plugin_directory_loads_the_std_plugin_from_its_library() {
    let dir = plugin_dir_with("loads-std", &[STD_LIBRARY]);
    let library = dir.path().join(library_file(STD_LIBRARY));
    let report = report_for(dir.path());
    assert!(report.failures().is_empty(), "{:?}", report.failures());
    let [plugin] = report.plugins() else {
        panic!("one library loads one Plugin: {:?}", report.plugins());
    };
    assert_eq!(plugin.name(), "std");
    assert_eq!(plugin.version(), "0.1.0");
    assert_eq!(
        plugin.source(),
        &PluginSource::Library(std::path::absolute(&library).expect("absolute path"))
    );
}

#[test]
fn a_file_that_is_no_library_is_reported_and_the_std_plugin_still_loads() {
    let dir = plugin_dir_with("reports-a-bad-file", &[STD_LIBRARY]);
    let bad = dir.path().join(format!("a-text-file.{DLL_EXTENSION}"));
    std::fs::write(&bad, "not a library").expect("write fixture");
    let report = report_for(dir.path());

    assert_eq!(report.plugins().len(), 1, "{:?}", report.plugins());
    let [failure] = report.failures() else {
        panic!("the text file is the one failure: {:?}", report.failures());
    };
    assert_eq!(failure.code, ErrorCode::PluginLoadFailed);
    assert_eq!(failure.facts.get(&ErrorFact::Reason), Some(&json!("open")));
    let expected = std::path::absolute(&bad).expect("absolute path");
    assert_eq!(
        failure.facts.get(&ErrorFact::Path),
        Some(&json!(expected.display().to_string()))
    );
}

#[test]
fn a_listing_reports_the_later_duplicate_in_filename_order() {
    let dir = plugin_dir_with("duplicate-std", &[STD_LIBRARY]);
    let original = dir.path().join(library_file(STD_LIBRARY));
    let earlier = dir.path().join(format!("a-first.{DLL_EXTENSION}"));
    std::fs::copy(&original, earlier).expect("copy the same Plugin under an earlier name");
    let listing = list_plugin_dir(dir.path()).expect("directory is read");
    assert_eq!(listing.loaded, ["std 0.1.0"]);
    let [failure] = listing.failed.as_slice() else {
        panic!("expected one duplicate: {:?}", listing.failed);
    };
    assert!(failure.contains(&library_file(STD_LIBRARY)), "{failure}");
    assert!(failure.contains("already loaded"), "{failure}");
}

#[test]
fn a_listing_names_each_plugin_that_loads_and_each_library_that_does_not() {
    let dir = plugin_dir_with("lists-std", &[STD_LIBRARY]);
    assert_eq!(
        list_plugin_dir(dir.path()).expect("directory is read"),
        PluginListing {
            loaded: vec!["std 0.1.0".to_owned()],
            failed: Vec::new()
        }
    );

    let bad = dir.path().join(format!("a-text-file.{DLL_EXTENSION}"));
    std::fs::write(&bad, "not a library").expect("write fixture");
    let listing = list_plugin_dir(dir.path()).expect("directory is read");
    assert_eq!(listing.loaded, ["std 0.1.0"]);
    let [failed] = listing.failed.as_slice() else {
        panic!("the text file is the one failure: {:?}", listing.failed);
    };
    let path = std::path::absolute(&bad).expect("absolute path");
    assert!(
        failed.starts_with(&format!("{}: ", path.display())),
        "{failed}"
    );

    let missing = list_plugin_dir(&dir.path().join("absent")).expect_err("no such directory");
    assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
}

#[tokio::test]
async fn a_missing_plugin_directory_loads_only_linked_plugins() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("absent");
    let tools = Tools::new(Some(&path), json!({}), run_vfs(&[]), None).expect("missing directory");
    let linked = Tools::new(None, json!({}), run_vfs(&[]), None).expect("linked Plugins");
    assert_eq!(names(&tools).await, names(&linked).await);
    assert!(!path.exists());
}

#[test]
fn a_plugin_directory_that_cannot_be_read_is_reported_and_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("plugins");
    std::fs::write(&file, "not a directory").expect("write fixture");
    let report = report_for(&file);
    assert_eq!(report.plugins(), []);
    let [failure] = report.failures() else {
        panic!("the directory is the one failure: {:?}", report.failures());
    };
    assert_eq!(failure.code, ErrorCode::PluginLoadFailed);
    assert_eq!(
        failure.facts.get(&ErrorFact::Reason),
        Some(&json!("directory"))
    );
    assert_eq!(
        failure.facts.get(&ErrorFact::Path),
        Some(&json!(file.display().to_string()))
    );
    assert!(list_plugin_dir(&file).is_err());
    assert!(Tools::new(Some(&file), json!({}), run_vfs(&[]), None).is_err());
}

#[tokio::test]
async fn std_reads_writes_replaces_and_deletes_in_the_chats_memory_root() {
    let files = run_vfs(&[]);
    let seed = files.acquire(Origin::new("seed")).expect("acquire");
    seed.write("/notes.md", b"hello\nworld\n").expect("seed");
    seed.write("/old.md", b"old\n").expect("seed");
    let (_dir, tools) = tools_for("reads-and-changes", &[STD_LIBRARY], files.clone());
    for (name, args, expected) in [
        ("Read", json!({"path": "/notes.md"}), "hello\nworld\n"),
        (
            "Write",
            json!({"path": "/out/new.md", "contents": "x"}),
            "Wrote 1 byte.",
        ),
        (
            "StrReplace",
            json!({"path": "/notes.md", "old_string": "world", "new_string": "there"}),
            "Made 1 replacement.",
        ),
        ("Delete", json!({"path": "/old.md"}), "Deleted the file."),
    ] {
        assert_eq!(
            call(&tools, name, args).await.as_deref(),
            Ok(expected),
            "{name}"
        );
    }
    let check = files.acquire(Origin::new("check")).expect("acquire");
    assert_eq!(check.read_string("/out/new.md").expect("read"), "x");
    assert_eq!(
        check.read_string("/notes.md").expect("read"),
        "hello\nthere\n"
    );
    assert!(!check.exists("/old.md").expect("exists"));
}

#[tokio::test]
async fn shell_reads_and_changes_the_same_files_as_std_but_not_another_chat() {
    let files = run_vfs(&[]);
    let (_dir, tools) = tools_for("shell", &[BASHKIT_LIBRARY, STD_LIBRARY], files.clone());
    call(
        &tools,
        "Write",
        json!({"path":"/notes.md", "contents":"hello\nworld\n"}),
    )
    .await
    .expect("seed");
    let text = call(&tools, "Shell", json!({
        "command": "cat /notes.md; mkdir /out; echo x > /out/new.md; sed -i s/world/there/ /notes.md"
    })).await.expect("shell runs");
    assert!(
        text.contains("Exit code: 0\n\nCommand output:\n\n```\nhello\nworld\n```"),
        "{text}"
    );
    assert_eq!(
        call(&tools, "Read", json!({"path":"/notes.md"}))
            .await
            .expect("read"),
        "hello\nthere\n"
    );
    let check = files.acquire(Origin::new("check")).expect("acquire");
    assert_eq!(check.read_string("/out/new.md").expect("read"), "x\n");
    let other = run_vfs(&[])
        .acquire(Origin::new("other"))
        .expect("other chat");
    assert!(!other.exists("/notes.md").expect("exists"));
    assert!(!other.exists("/out/new.md").expect("exists"));
}

#[test]
fn read_mcp_servers_handles_paths_and_json_shapes() {
    const CONTENT_CASES: &[(&str, &str, &str)] = &[
        ("empty-file", "", "{}"),
        ("malformed-json", r#"{ "mcpServers": "#, "{}"),
        ("array-root", "[]", "{}"),
        ("null-root", "null", "{}"),
        ("array-mcp-servers", r#"{ "mcpServers": [] }"#, "{}"),
        ("null-mcp-servers", r#"{ "mcpServers": null }"#, "{}"),
        ("string-mcp-servers", r#"{ "mcpServers": "bad" }"#, "{}"),
        ("missing-mcp-servers-key", r#"{ "inputs": [] }"#, "{}"),
        ("empty-mcp-servers-object", r#"{ "mcpServers": {} }"#, "{}"),
        (
            "mixed-invalid-entry-preserved",
            r#"{ "mcpServers": { "a": 1, "b": { "url": "x" } } }"#,
            r#"{ "a": 1, "b": { "url": "x" } }"#,
        ),
        (
            "valid-multi-server-ignores-other-keys",
            r#"{ "inputs": [{ "id": "token" }], "mcpServers": { "wg21": { "url": "https://example.test/mcp" }, "GitHub": { "command": "x", "args": ["a"] }, "docs": { "url": "https://example.test/docs" } } }"#,
            r#"{ "wg21": { "url": "https://example.test/mcp" }, "GitHub": { "command": "x", "args": ["a"] }, "docs": { "url": "https://example.test/docs" } }"#,
        ),
    ];

    for &(label, text, expected_json) in CONTENT_CASES {
        let (_dir, path) = mcp_file(text);
        let expected: serde_json::Value = serde_json::from_str(expected_json)
            .unwrap_or_else(|e| panic!("{label}: valid expected JSON: {e}"));
        assert_eq!(read_mcp_servers(Some(&path)), expected, "{label}");
    }

    assert_eq!(read_mcp_servers(None), json!({}), "none-path");
    let dir = tempfile::TempDir::new().expect("tempdir");
    assert_eq!(
        read_mcp_servers(Some(&dir.path().join("absent.json"))),
        json!({}),
        "missing-file"
    );
    let sub = dir.path().join("mcp-dir");
    std::fs::create_dir(&sub).expect("directory in file's place");
    assert_eq!(read_mcp_servers(Some(&sub)), json!({}), "directory-path");
    let bad_utf8 = dir.path().join("bad-utf8.json");
    std::fs::write(&bad_utf8, [0xff, 0xfe]).expect("write invalid utf8");
    assert_eq!(
        read_mcp_servers(Some(&bad_utf8)),
        json!({}),
        "non-utf8-file"
    );
}

#[test]
fn a_configured_mount_is_seen_read_only_and_a_bad_mount_point_is_left_out() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    std::fs::write(dir.path().join("kept.txt"), "kept").expect("the host file is written");
    let mount = |at: &str| MountConfig {
        source: dir.path().to_path_buf(),
        at: at.to_owned(),
    };
    let vfs = mounted(&[
        mount("/~/Downloads"),
        mount("relative"),
        mount("/"),
        mount("/a/.."),
        mount("/a/../.."),
        mount("/../a"),
        mount("/a\\.."),
        MountConfig {
            source: PathBuf::from("."),
            at: "/relative".to_owned(),
        },
    ]);
    let access = vfs
        .acquire(Origin::new("mounts"))
        .expect("the filesystem is acquired");
    let names = |path: &str| {
        access
            .list(path)
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|entry| entry.name.clone())
                    .collect::<Vec<_>>()
            })
            .map_err(|error| error.to_string())
    };

    assert_eq!(
        (
            names("/"),
            names("/~/Downloads"),
            access.write("/~/Downloads/new.txt", b"x")
        ),
        (
            Ok(Vec::from(["~".to_owned()])),
            Ok(Vec::from(["kept.txt".to_owned()])),
            Err(VfsError::ReadOnly {
                path: "/~/Downloads/new.txt".to_owned()
            })
        )
    );
}

#[test]
fn configured_mounts_nest_whatever_their_order() {
    let outer = tempfile::TempDir::new().expect("tempdir");
    let inner = tempfile::TempDir::new().expect("tempdir");
    std::fs::write(outer.path().join("outer.txt"), "outer").expect("the outer file is written");
    std::fs::write(inner.path().join("inner.txt"), "inner").expect("the inner file is written");
    let mount = |source: &Path, at: &str| MountConfig {
        source: source.to_path_buf(),
        at: at.to_owned(),
    };
    let read = |mounts: &[MountConfig]| {
        let access = mounted(mounts)
            .acquire(Origin::new("nested"))
            .expect("the filesystem is acquired");
        (access.read("/a/outer.txt"), access.read("/a/b/inner.txt"))
    };
    let expected = (Ok(b"outer".to_vec()), Ok(b"inner".to_vec()));

    assert_eq!(
        (
            read(&[mount(inner.path(), "/a/b"), mount(outer.path(), "/a")]),
            read(&[mount(outer.path(), "/a"), mount(inner.path(), "/a/b")])
        ),
        (expected.clone(), expected)
    );
}

#[test]
fn duplicate_mount_points_keep_the_first_mount() {
    let first = tempfile::TempDir::new().expect("tempdir");
    let second = tempfile::TempDir::new().expect("tempdir");
    std::fs::write(first.path().join("only.txt"), "first").expect("the first file is written");
    std::fs::write(second.path().join("only.txt"), "second").expect("the second file is written");
    let access = mounted(&[
        MountConfig {
            source: first.path().to_path_buf(),
            at: "/dup".to_owned(),
        },
        MountConfig {
            source: second.path().to_path_buf(),
            at: "/dup/".to_owned(),
        },
    ])
    .acquire(Origin::new("duplicate"))
    .expect("the filesystem is acquired");

    assert_eq!(access.read("/dup/only.txt"), Ok(b"first".to_vec()));

    let fallback = mounted(&[
        MountConfig {
            source: first.path().join("missing"),
            at: "/dup".to_owned(),
        },
        MountConfig {
            source: second.path().to_path_buf(),
            at: "/dup/".to_owned(),
        },
    ])
    .acquire(Origin::new("duplicate-after-missing"))
    .expect("the filesystem is acquired");

    assert_eq!(fallback.read("/dup/only.txt"), Ok(b"second".to_vec()));
}

async fn ready(chat: &Conversation) {
    let mut events = chat.subscribe_events();
    if !chat.input_opened() {
        let first = tokio::time::timeout(DEADLINE, events.recv())
            .await
            .expect("chat starts in time")
            .expect("chat starts");
        assert_eq!(first.event, ChatEvent::AwaitingInput);
    }
    assert_eq!(chat.state(), SessionState::Alive);
}

#[tokio::test]
async fn launch_holds_its_conversation_before_returning() {
    let (state, _dir) = state_for();
    let sessions = state.agents();

    let (conversation, _receivers, hold) = sessions.launch().expect("launch succeeds");

    assert_eq!(
        sessions
            .discard(conversation.id().as_str(), None)
            .await
            .map_err(|(refusal, released)| (refusal.to_string(), released)),
        Err((DiscardRefusal::Open.to_string(), false))
    );
    ready(&conversation).await;
    drop(hold);
    tokio::time::pause();
    tokio::time::advance(Duration::from_hours(24)).await;
    let id = conversation.id().as_str();
    let (attached, _, hold) = sessions
        .reconnect(id)
        .expect("detached run stays available");
    assert_eq!(conversation, attached);
    hold.release();
    sessions
        .discard(id, None)
        .await
        .expect("an unheld run can be discarded");
    assert_eq!(conversation.state(), SessionState::Closed);
    assert!(sessions.reconnect(id).is_none());
}

#[tokio::test]
async fn shutdown_drains_attached_and_detached_chats_waiting_for_input() {
    let (state, _dir) = state_for();
    let sessions = state.agents();
    let (attached, _, _hold) = sessions.launch().expect("chat launches");
    let (detached, _, hold) = sessions.launch().expect("chat launches");
    drop(hold);
    tokio::join!(ready(&attached), ready(&detached));
    tokio::time::timeout(Duration::from_secs(5), sessions.shutdown())
        .await
        .expect("shutdown completes");
    for conversation in [attached, detached] {
        assert_eq!(conversation.state(), SessionState::Closed);
        assert!(sessions.get(conversation.id().as_str()).is_none());
    }
    assert!(sessions.launch().is_err());
}

#[tokio::test]
async fn discarding_unknown_valid_id_does_not_broadcast_list_change() {
    let (state, _dir) = state_for();
    let sessions = state.agents();
    let lists = sessions.subscribe_lists();
    let id = ConversationId::fresh();
    assert!(matches!(
        sessions.discard(id.as_str(), None).await,
        Err((DiscardRefusal::Unknown, false))
    ));
    assert!(!lists.has_changed().expect("the list is open"));
}
