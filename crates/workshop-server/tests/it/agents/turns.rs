//! The turn cycle over `/agents/ws`: the agent's waits on its inbox and a
//! full turn's deltas and indexed durable events, a message queued during a
//! turn while its tool call runs, reconnect history ending on the agent's
//! wait, and a stop that keeps the conversation's run and its wait.

use axum::http::StatusCode;
use axum::response::IntoResponse;
use tokio::sync::Notify;

use crate::common::call_round;

use super::*;

/// The chat opens with a wait before the first input.
fn first_wait() -> serde_json::Value {
    json!({
        "type": "agent_event",
        "index": 0,
        "event": { "kind": "awaiting_input", "section": "", "turn": 0, "content": "" },
    })
}

#[tokio::test]
async fn a_full_turn_streams_deltas_and_indexed_events_sharing_the_reply_id() {
    let (base, _dir, _state) = spawn_agent_server().await;
    let mut socket = connect(&base).await;
    let _session = launch(&mut socket).await;

    // Turn one, after the agent's first wait on its inbox.
    assert_eq!(
        next_wait(&mut socket).await,
        first_wait(),
        "the agent parking on its empty inbox is the log's first entry"
    );
    answer(&mut socket, "ping").await;
    let turn = collect_turn(&mut socket).await;

    assert_eq!(
        delta_text(&turn),
        "echo:ping",
        "the live text deltas assemble the reply"
    );
    assert!(
        turn.deltas
            .iter()
            .filter(|delta| delta["kind"] == "text")
            .count()
            >= 2,
        "the mock splits content, so the turn streams multiple live chunks"
    );
    let first_reply = turn.events.last().expect("completed reply")["reply"]
        .as_u64()
        .expect("numeric reply id");
    assert!(
        turn.deltas
            .iter()
            .all(|delta| delta["reply"] == first_reply),
        "every first-turn delta is stamped with the completed reply id: {:?}",
        turn.deltas
    );
    let kinds: Vec<&str> = turn
        .events
        .iter()
        .filter_map(|event| event["event"]["kind"].as_str())
        .collect();
    assert_eq!(
        kinds,
        ["user_message", "agent_thought", "agent_message"],
        "the durable record of one turn: the operator's message, thinking, reply - the \
         message frames as the operator's own, so no tool_call_update exists"
    );
    let indices: Vec<u64> = turn
        .events
        .iter()
        .filter_map(|event| event["index"].as_u64())
        .collect();
    assert_eq!(
        indices,
        [1, 2, 3],
        "durable frames are stamped with monotonically increasing log indices"
    );
    assert_eq!(turn.events[0]["event"]["content"], "ping");
    assert!(
        turn.events[0].get("reply").is_none(),
        "a user_message settles no deltas, so its reply id is omitted"
    );
    assert_eq!(
        turn.events[1]["reply"], first_reply,
        "the thinking event supersedes the reasoning deltas of its round"
    );
    assert_eq!(turn.events[2]["event"]["content"], "echo:ping");
    assert_eq!(
        turn.events[2]["reply"], first_reply,
        "deltas and the completed reply share the superseding event id"
    );

    // The next message works: the agent waits again, and the full turn
    // cycle repeats with the next reply id and continuing indices.
    assert_eq!(next_wait(&mut socket).await["index"], 4);
    answer(&mut socket, "pong").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(delta_text(&turn), "echo:pong");
    assert!(
        turn.deltas
            .iter()
            .all(|delta| delta["reply"] == first_reply + 1),
        "the second round's deltas are stamped with the next reply id"
    );
    let indices: Vec<u64> = turn
        .events
        .iter()
        .filter_map(|event| event["index"].as_u64())
        .collect();
    assert_eq!(indices, [5, 6, 7], "indices continue across turns");
    assert_eq!(turn.events[2]["reply"], first_reply + 1);
    socket.close().await;
}

/// A loopback MCP tool gives the test a deterministic pause inside a real
/// tool call without configuring an external search service.
async fn search_tool(started: Arc<Notify>, release: Arc<Notify>) -> String {
    let mcp = post(
        move |axum::Json(request): axum::Json<serde_json::Value>| async move {
            let result = match request["method"].as_str() {
                Some("initialize") => json!({
                    "protocolVersion": request["params"]["protocolVersion"],
                    "capabilities":{"tools":{}},
                    "serverInfo":{"name":"fixture","version":"1"}
                }),
                Some("notifications/initialized") => return StatusCode::ACCEPTED.into_response(),
                Some("tools/list") => json!({"tools":[{
                    "name":"search", "description":"Search docs", "inputSchema":{"type":"object"}
                }]}),
                Some("tools/call") => {
                    assert_eq!(request["params"]["name"], "search");
                    assert_eq!(request["params"]["arguments"]["query"], "docs");
                    started.notify_one();
                    release.notified().await;
                    json!({"content":[{"type":"text","text":"found docs"}]})
                }
                _ => return StatusCode::BAD_REQUEST.into_response(),
            };
            axum::Json(json!({"jsonrpc":"2.0","id":request["id"],"result":result})).into_response()
        },
    );
    let (addr, _task) = workshop_support::fixtures::serve(Router::new().route("/mcp", mcp)).await;
    format!("http://{addr}/mcp")
}

#[tokio::test]
async fn a_message_sent_during_a_tool_call_queues_a_turn_after_the_tool_exchange() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let (searching, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let url = search_tool(Arc::clone(&searching), Arc::clone(&release)).await;
    let dir = tempfile::TempDir::new().expect("tempdir");
    let path = dir.path().join("mcp.json");
    std::fs::write(
        &path,
        json!({"mcpServers":{"docs":{"url":url}}}).to_string(),
    )
    .expect("MCP fixture settings");
    let mut config = chat_config(dir.path());
    config.agents.mcp = Some(path);
    let captured = Arc::clone(&requests);
    let provider = agent_provider(post(move |body: String| async move {
        record_request(&captured, &body);
        let round = captured.lock().expect("request capture").len();
        match round {
            1 => call_round(
                "test-model",
                "call_1",
                "mcp_docs__search",
                &json!({"query":"docs"}),
            ),
            2 => echo_stream("test-model", "done"),
            _ => echo_completions(body).await,
        }
    }))
    .await;
    let (state, base) = spawn_direct_router(&config, &provider).await;
    state
        .menu()
        .set_selected("openai/test-model")
        .expect("fixture model");
    let mut socket = connect(&base).await;
    launch(&mut socket).await;

    next_wait(&mut socket).await;
    answer(&mut socket, "find the docs").await;
    socket
        .recv_until(Duration::from_secs(10), |frame| {
            assert_ne!(frame["type"], "error", "{frame}");
            frame["event"]["kind"] == "tool_call"
        })
        .await;
    tokio::time::timeout(Duration::from_secs(10), searching.notified())
        .await
        .expect("the model's search call is running");
    answer(&mut socket, "also check the tests").await;

    // The list reply confirms that the socket accepted the queued message
    // before the held tool was released.
    socket.send_json(&json!({"type":"list"})).await;
    assert_eq!(socket.recv_json().await["type"], "agents");
    assert_eq!(
        requests
            .lock()
            .expect("the request capture lock is healthy")
            .len(),
        1,
        "the message asks for no model round while the search runs"
    );

    release.notify_one();
    let first = collect_turn(&mut socket).await;
    assert_eq!(first.events[0]["event"]["kind"], "tool_call_update");
    assert_eq!(first.events[0]["event"]["tool_call_id"], "call_1");
    assert_eq!(delta_text(&first), "echo:done");
    let queued = collect_turn(&mut socket).await;
    assert_eq!(queued.waits, [] as [serde_json::Value; 0]);
    assert_eq!(queued.events[0]["event"]["kind"], "user_message");
    assert_eq!(queued.events[0]["event"]["content"], "also check the tests");
    assert!(queued.events[0].get("reply").is_none());
    assert_eq!(delta_text(&queued), "echo:also check the tests");
    next_wait(&mut socket).await;
    let requests = requests
        .lock()
        .expect("the request capture lock is healthy")
        .clone();
    assert_eq!(requests.len(), 3);
    let sent = requests[2].request.messages();
    let roles: Vec<_> = sent.iter().map(|message| message.role().as_str()).collect();
    assert_eq!(
        roles,
        ["user", "assistant", "tool", "assistant", "user"],
        "the search call finished and its result went first: {sent:?}"
    );
    assert_eq!(item_tool_call_id(&sent[2]), Some("call_1"));
    assert_eq!(
        item_text(&sent[2]),
        first.events[0]["event"]["content"]
            .as_str()
            .expect("tool content")
    );
    assert_eq!(item_text(&sent[3]), "echo:done");
    assert_eq!(item_text(&sent[4]), "also check the tests");
    socket.close().await;
}

#[tokio::test]
async fn reconnect_reads_the_log_and_ends_on_the_agents_wait() {
    let (base, _dir, _state) = spawn_agent_server().await;
    let mut socket = connect(&base).await;
    let session = launch(&mut socket).await;
    let opening = next_wait(&mut socket).await;
    answer(&mut socket, "ping").await;
    let live = collect_turn(&mut socket).await;
    let pending = next_wait(&mut socket).await;
    // The socket dies mid-session; the session survives.
    socket.close().await;

    let mut socket = connect(&base).await;
    socket
        .send_json(&json!({ "type": "attach", "session": session }))
        .await;
    let frame = socket.recv_json().await;
    assert_eq!(
        frame["type"], "agent_session",
        "attach is acknowledged: {frame}"
    );
    let history = collect_turn(&mut socket).await;
    assert_eq!(
        history.waits,
        [opening],
        "the history opens with the wait the first message answered"
    );
    assert_eq!(
        history.events, live.events,
        "reconnect reads the same in-memory entries: same indices, stamps, events"
    );
    assert_eq!(
        next_wait(&mut socket).await,
        pending,
        "the transcript ends on the agent's wait for its next message"
    );

    // The reattached session is live: the next message runs a full turn.
    answer(&mut socket, "again").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(delta_text(&turn), "echo:again");
    socket.close().await;
}

#[tokio::test]
async fn a_cancel_while_the_agent_waits_leaves_the_wait_and_the_next_message_answers_it() {
    let (base, _dir, state) = spawn_agent_server().await;
    let mut socket = connect(&base).await;
    let session = launch(&mut socket).await;
    next_wait(&mut socket).await;
    let run = state
        .agents()
        .active(&session)
        .expect("the conversation's run has begun");

    socket.send_json(&json!({ "type": "cancel" })).await;
    answer(&mut socket, "after cancel").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(
        delta_text(&turn),
        "echo:after cancel",
        "the wait the stop left answers the next message with a full turn"
    );
    assert!(
        turn.waits.is_empty(),
        "the stop never woke the wait, so it did not wait again: {:?}",
        turn.waits
    );
    assert_eq!(
        state.agents().active(&session),
        Some(run),
        "the stop keeps the conversation's one run"
    );
    socket.close().await;
}

#[tokio::test]
async fn a_stop_keeps_the_conversations_one_run_while_transcript_indices_continue() {
    let (base, _dir, state) = spawn_agent_server().await;
    let mut socket = connect(&base).await;
    let session = launch(&mut socket).await;
    next_wait(&mut socket).await;
    answer(&mut socket, "ping").await;
    let first = collect_turn(&mut socket).await;
    let run = state
        .agents()
        .active(&session)
        .expect("the conversation's run has begun");

    assert_eq!(next_wait(&mut socket).await["index"], 4);
    socket.send_json(&json!({ "type": "cancel" })).await;
    answer(&mut socket, "pong").await;
    let second = collect_turn(&mut socket).await;

    assert_eq!(delta_text(&second), "echo:pong");
    let indices: Vec<u64> = first
        .events
        .iter()
        .chain(&second.events)
        .filter_map(|event| event["index"].as_u64())
        .collect();
    assert_eq!(
        indices,
        [1, 2, 3, 5, 6, 7],
        "the transcript keeps numbering across the stop, around the agent's waits"
    );
    assert_eq!(
        state.agents().active(&session),
        Some(run),
        "the stop keeps the conversation's one run"
    );
    socket.close().await;
}
