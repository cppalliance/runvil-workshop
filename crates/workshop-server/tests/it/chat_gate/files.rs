//! The tool gates: the tools a model calls change the files of the chat's
//! run. The file tools make, edit, and delete a file, and the shell makes
//! one that the file tools read. The transcript and the model's next
//! request hold each answer. Reattaching reads the same calls and results
//! without issuing another completion. Web calls exercise the shipped
//! Plugin's local refusals without contacting an external service.

use super::*;
use crate::agents::Turn;

/// One call of the scripted model: a tool's wire name and its arguments.
type Call = (&'static str, serde_json::Value);

/// The scripted mock: the first request gets the first of `calls` as a
/// round of one tool call, the second request the second, and every
/// request after the last call streams `echo:done`. Every request body is
/// captured.
fn scripted_completions(captured: &CapturedRequests, calls: &[Call], body: &str) -> Response {
    let request: InferWireRequest =
        serde_json::from_str(body).expect("the request is valid InferWireRequest JSON");
    assert_eq!(request.request.model().name(), "test-model");
    let round = {
        let mut captured = captured.lock().expect("the capture lock is healthy");
        captured.push(request);
        captured.len() - 1
    };
    match calls.get(round) {
        Some((name, arguments)) => {
            call_round("test-model", &format!("call_{round}"), name, arguments)
        }
        None => echo_stream("test-model", "done"),
    }
}

/// Spawns the gate server over the scripted mock, with `test-model` in
/// the retained catalog and selected in the menu.
async fn spawn_scripted_server(calls: Vec<Call>, mounts: Vec<MountConfig>) -> GateServer {
    spawn_gate(&["test-model"], mounts, move |captured, body| {
        scripted_completions(captured, &calls, body)
    })
    .await
}

/// What each tool call of `turn` answered, in order: the content of each
/// `tool_call_update` event, which is what the transcript shows.
fn tool_results(turn: &Turn) -> Vec<String> {
    turn.events
        .iter()
        .filter(|frame| frame["event"]["kind"] == "tool_call_update")
        .map(|frame| {
            frame["event"]["content"]
                .as_str()
                .expect("a tool result holds text")
                .to_owned()
        })
        .collect()
}

/// The tool message each request after the first ends with, in order:
/// what the model reads as the answer to the call of its last reply.
fn shown_answers(requests: &[InferWireRequest]) -> Vec<String> {
    requests
        .iter()
        .skip(1)
        .enumerate()
        .map(|(index, request)| {
            let messages = request.request.messages();
            let [.., assistant, last] = messages else {
                panic!("a tool answer must follow its call");
            };
            assert_eq!(assistant.role(), MessageRole::Assistant);
            let call = assistant
                .tool_calls()
                .next()
                .expect("assistant message carries a tool call");
            assert_eq!(call.id, format!("call_{index}"));
            assert_eq!(
                last.role(),
                MessageRole::Tool,
                "the request ends with a tool message"
            );
            assert_eq!(item_tool_call_id(last), Some(call.id.as_str()));
            item_text(last)
        })
        .collect()
}

/// Sends the operator's `text` to a chat launched on `server` and returns
/// the session with the turn the scripted model's calls and reply make.
async fn run_turn(server: &GateServer, socket: &mut JsonSocket, text: &str) -> (String, Turn) {
    let session = launch_chat(socket).await;
    next_wait(socket).await;
    answer(socket, text).await;
    let turn = collect_turn(socket).await;
    assert_eq!(
        delta_text(&turn),
        "echo:done",
        "the turn ends with the reply"
    );
    assert_eq!(
        shown_answers(&server.captured.lock().expect("the capture lock is healthy")),
        tool_results(&turn),
        "the model reads each answer in its next request as the transcript shows it"
    );
    (session, turn)
}

#[tokio::test]
async fn grep_streams_progress_for_its_call_but_only_matches_reach_history() {
    let root = tempfile::tempdir().unwrap();
    for i in 0..65 {
        let body = if i == 0 { "TODO" } else { "done" };
        std::fs::write(root.path().join(format!("{i}.rs")), body).unwrap();
    }
    let server = spawn_scripted_server(
        vec![(
            "Grep",
            json!({"path":"/src","glob":"*.rs","pattern":"TODO"}),
        )],
        vec![MountConfig {
            source: root.path().to_owned(),
            at: "/src".into(),
        }],
    )
    .await;
    let mut socket = connect_chat(&server.ws_base).await;
    let (session, turn) = run_turn(&server, &mut socket, "find TODO").await;
    let batch = turn
        .events
        .iter()
        .find(|f| f["event"]["kind"] == "tool_call")
        .unwrap();
    let progress = turn.deltas.iter().find(|f| f["kind"] == "tool").unwrap();
    assert_eq!(progress["reply"], batch["reply"]);
    assert_eq!(progress["tool_call_id"], "call_0");
    assert_eq!(progress["content"], "32 files searched\n");
    assert_eq!(tool_results(&turn), ["/src/0.rs\n  1:TODO"]);
    next_wait(&mut socket).await;
    socket.send_json(&json!({"type":"close"})).await;
    socket
        .send_json(&json!({"type":"resume","session":session}))
        .await;
    let history = collect_turn(&mut socket).await;
    assert_eq!(history.events, turn.events);
    assert_eq!(history.deltas, [] as [serde_json::Value; 0]);
    assert_eq!(server.captured.lock().unwrap().len(), 2);
    socket.close().await;
}

#[tokio::test]
async fn web_tools_return_local_refusals_to_the_model() {
    let server = spawn_scripted_server(
        vec![
            ("web_search", json!({"query": "docs"})),
            ("web_fetch", json!({"url": "https://127.0.0.1/"})),
        ],
        Vec::new(),
    )
    .await;
    let mut socket = connect_chat(&server.ws_base).await;
    let (_, turn) = run_turn(&server, &mut socket, "check the docs").await;
    let results = tool_results(&turn);
    assert_eq!(results.len(), 2);
    assert!(
        results[0].contains("host offers no web search"),
        "{results:?}"
    );
    assert!(results[1].contains("ip literal"), "{results:?}");
    socket.close().await;
}

/// GATE 15 - changing files with the file tools. The model's `Write`
/// makes a file under a directory that is absent, its `StrReplace` edits
/// the file, and its `Delete` removes it: the `Read` after the edit
/// answers the edited text, and the `ListDir` after the removal lists the
/// directory without the file. Each answer identifies the original tool
/// call and every call and answer keeps its index across a reconnect.
#[tokio::test]
async fn gate_the_models_file_tool_calls_change_a_file_of_the_run() {
    const NOTE: &str = "/notes/todo.md";
    const TEXT: &str = "alpha\nbeta\n";
    let server = spawn_scripted_server(
        vec![
            ("Write", json!({ "path": NOTE, "contents": TEXT })),
            (
                "StrReplace",
                json!({ "path": NOTE, "old_string": "beta", "new_string": "BETA" }),
            ),
            ("Read", json!({ "path": NOTE })),
            ("Delete", json!({ "path": NOTE })),
            ("ListDir", json!({ "target_directory": "/notes" })),
        ],
        Vec::new(),
    )
    .await;
    let mut socket = connect_chat(&server.ws_base).await;
    let (session, turn) = run_turn(&server, &mut socket, "keep a note").await;

    let results = tool_results(&turn);
    assert_eq!(results.len(), 5, "one answer for each call: {results:?}");
    assert_eq!(results[0], "Wrote 11 bytes.");
    assert_eq!(results[1], "Made 1 replacement.");
    assert!(
        results[2].contains("alpha\nBETA\n"),
        "Read answers the edited file: {}",
        results[2]
    );
    assert_eq!(results[3], "Deleted the file.");
    assert!(
        results[4].contains("/notes/") && !results[4].contains("todo.md"),
        "ListDir lists the directory Write made, without the file Delete removed: {}",
        results[4]
    );

    let calls = turn
        .events
        .iter()
        .filter(|frame| frame["event"]["kind"] == "tool_call")
        .map(|frame| {
            serde_json::from_str::<serde_json::Value>(
                frame["event"]["content"].as_str().expect("call batch"),
            )
            .expect("valid calls")
        })
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), results.len());
    assert_eq!(
        calls[0][0]["arguments"],
        json!({"path":NOTE,"contents":TEXT})
    );
    for (index, answer) in turn
        .events
        .iter()
        .filter(|frame| frame["event"]["kind"] == "tool_call_update")
        .enumerate()
    {
        let call_id = format!("call_{index}");
        assert_eq!(calls[index][0]["id"], call_id);
        assert_eq!(answer["event"]["tool_call_id"], call_id);
    }
    next_wait(&mut socket).await;
    socket.send_json(&json!({"type":"close"})).await;
    socket
        .send_json(&json!({"type":"resume","session":session}))
        .await;
    let ack = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] != "agents")
        .await;
    assert_eq!(ack["session"], session);
    let history = collect_turn(&mut socket).await;
    assert_eq!(history.events, turn.events);
    assert_eq!(history.deltas, [] as [serde_json::Value; 0]);
    next_wait(&mut socket).await;
    assert_eq!(
        server.captured.lock().expect("request lock").len(),
        6,
        "reattachment reads history without another tool round"
    );
    socket.close().await;
}

/// GATE 16 - changing files with the shell. The model's `Shell` call
/// makes a file under a directory that is absent and reads it back, and
/// the file tools read the same file, because both Packs work in the
/// files of the one run.
#[tokio::test]
async fn gate_the_models_shell_call_makes_a_file_the_file_tools_read() {
    const FILE: &str = "/work/a.txt";
    let server = spawn_scripted_server(
        vec![
            (
                "Shell",
                json!({ "command": format!("echo hello > {FILE}; cat {FILE}") }),
            ),
            ("Read", json!({ "path": FILE })),
        ],
        Vec::new(),
    )
    .await;
    let mut socket = connect_chat(&server.ws_base).await;
    let (_session, turn) = run_turn(&server, &mut socket, "make a file").await;

    let results = tool_results(&turn);
    assert_eq!(results.len(), 2, "one answer for each call: {results:?}");
    assert!(
        results[0].contains("Exit code: 0\n\nCommand output:\n\n```\nhello\n```"),
        "the shell writes the file and reads it back: {}",
        results[0]
    );
    assert!(
        results[1].contains("hello\n"),
        "Read answers the file the shell made: {}",
        results[1]
    );
    socket.close().await;
}

#[tokio::test]
async fn gate_the_models_file_tools_see_a_configured_mount() {
    let downloads = tempfile::TempDir::new().expect("tempdir");
    std::fs::write(downloads.path().join("report.pdf"), "pdf").expect("the host file is written");
    let server = spawn_scripted_server(
        vec![("ListDir", json!({ "target_directory": "/~/Downloads" }))],
        Vec::from([MountConfig {
            source: downloads.path().to_path_buf(),
            at: "/~/Downloads".to_owned(),
        }]),
    )
    .await;
    let mut socket = connect_chat(&server.ws_base).await;
    let (_session, turn) = run_turn(&server, &mut socket, "list my downloads").await;

    let results = tool_results(&turn);
    assert_eq!(results.len(), 1, "one answer for the call: {results:?}");
    assert!(
        results[0].contains("report.pdf"),
        "ListDir lists the mounted directory: {}",
        results[0]
    );
    socket.close().await;
}

#[tokio::test]
async fn chat_reads_a_mount_and_a_refused_write_leaves_the_file_unchanged() {
    let mounted = tempfile::TempDir::new().expect("mount");
    let file = mounted.path().join("note.txt");
    std::fs::write(&file, "original note").expect("seed note");
    let server = spawn_scripted_server(
        vec![
            ("Read", json!({"path": "/notes/note.txt"})),
            (
                "Write",
                json!({"path": "/notes/note.txt", "contents": "changed"}),
            ),
        ],
        vec![MountConfig {
            source: mounted.path().to_path_buf(),
            at: "/notes".into(),
        }],
    )
    .await;
    let mut socket = connect_chat(&server.ws_base).await;
    launch_chat(&mut socket).await;
    next_wait(&mut socket).await;
    answer(&mut socket, "read then write the note").await;
    let frames = socket
        .recv_frames_until(Duration::from_secs(10), is_awaiting)
        .await;
    let results = frames
        .iter()
        .filter(|frame| frame["event"]["kind"] == "tool_call_update")
        .map(|frame| &frame["event"])
        .collect::<Vec<_>>();
    assert_eq!(
        results.len(),
        2,
        "both calls return to the model: {frames:?}"
    );
    assert!(
        results[0]["content"]
            .as_str()
            .is_some_and(|text| text.contains("original note"))
    );
    assert_eq!(results[1]["tool_call_id"], "call_1");
    assert!(
        results[1]["content"]
            .as_str()
            .is_some_and(|text| text.contains("read-only")),
        "the model learns why Write failed: {results:?}"
    );
    assert_eq!(
        std::fs::read_to_string(file).expect("note reads"),
        "original note"
    );
    socket.close().await;
}
