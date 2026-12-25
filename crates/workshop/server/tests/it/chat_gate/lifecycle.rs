//! Run lifecycle gates: the dropdown's pick serving each next round, and
//! delayed startup convergence on the server broker's catalog wait.

use super::*;

/// GATE 3 - model switch. The dropdown's pick is read at each round, so
/// a model picked between turns serves the live run's next round, and
/// the transcript keeps each round's own model across a reattach.
#[tokio::test]
async fn gate_a_model_picked_between_turns_serves_the_next_round() {
    let server = spawn_chat_server(&["model-a", "model-b"]).await;
    let mut socket = connect_chat(&server.ws_base).await;
    let session = launch_chat(&mut socket).await;

    next_wait(&mut socket).await;
    answer(&mut socket, "one").await;
    let turn = collect_turn(&mut socket).await;
    let reply = turn.events.last().expect("the first turn completes");
    assert_eq!(
        reply["event"]["model"], "model-a",
        "the first turn runs on the selected model"
    );

    server
        .state
        .menu()
        .set_selected("model-b")
        .expect("model-b is in the retained catalog");

    next_wait(&mut socket).await;
    answer(&mut socket, "two").await;
    let turn = collect_turn(&mut socket).await;
    let reply = turn.events.last().expect("the second turn completes");
    assert_eq!(
        reply["event"]["model"], "model-b",
        "the next round's reply names the model picked between turns"
    );
    {
        let requests = server.captured.lock().expect("the capture lock is healthy");
        assert_eq!(requests[0]["model"], "model-a");
        assert_eq!(
            requests[1]["model"], "model-b",
            "the next round is sent to the new pick"
        );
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
    for model in ["model-a", "model-b"] {
        let history = collect_turn(&mut socket).await;
        assert!(history.deltas.is_empty());
        assert_eq!(
            history.events.last().expect("previous reply")["event"]["model"],
            model
        );
    }
    next_wait(&mut socket).await;
    assert_eq!(
        server.captured.lock().expect("request lock").len(),
        2,
        "reattachment sends no completion"
    );
    socket.close().await;
}

/// GATE 8 - delayed startup convergence. Launch acknowledgment may precede
/// the Gateway catalog, but the run waits in the server's broker until
/// the catalog holds a chat-capable model, then binds the selection made
/// meanwhile. Transcription-only publication neither readies nor starts
/// chat.
#[tokio::test]
async fn gate_delayed_catalog_starts_chat_only_after_a_chat_model_arrives() {
    let server = spawn_chat_server(&[]).await;
    server.state.menu().set_gateway_reachable(true);
    let mut socket = connect_chat(&server.ws_base).await;
    let session = launch_chat(&mut socket).await;
    let mut workbench = JsonSocket::connect(&format!("{}/ws", server.ws_base)).await;
    let initial = workbench
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "models")
        .await;
    assert_eq!(initial["models"], json!([]));

    assert_chat_quiet(&server, &session, &mut socket).await;
    server.state.catalog().publish(vec![
        json!({"id": "whisper-base-en", "kind": "transcription", "object": "model"}),
        json!({"id": "whisper-small-en", "kind": "transcription", "object": "model"}),
        json!({"id": "realtime-transcribe", "kind": "transcription", "object": "model"}),
    ]);
    server.state.menu().reconcile_catalog();
    assert!(
        server.state.menu().set_selected("whisper-base-en").is_err(),
        "a transcription-only entry cannot become the selected chat binding"
    );
    let speech_only = workbench
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "models")
        .await;
    assert_eq!(
        speech_only["models"],
        json!([]),
        "the shared catalog feeding both model menus publishes no speech-only choices"
    );
    assert_chat_quiet(&server, &session, &mut socket).await;

    server.state.catalog().publish(vec![
        json!({"id": "whisper-base-en", "kind": "transcription", "object": "model"}),
        json!({"id": "claude-opus-4-6", "kind": "chat", "object": "model"}),
        json!({"id": "whisper-small-en", "kind": "transcription", "object": "model"}),
        json!({"id": "realtime-transcribe", "kind": "transcription", "object": "model"}),
    ]);
    server.state.menu().reconcile_catalog();
    server
        .state
        .menu()
        .set_selected("claude-opus-4-6")
        .expect("the chat model is selectable");
    let chat_only = workbench
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "models")
        .await;
    assert_eq!(
        chat_only["models"],
        json!([{"id": "claude-opus-4-6", "kind": "chat", "object": "model"}]),
        "both chat-facing choosers receive only the chat-capable model"
    );
    next_wait(&mut socket).await;
    answer(&mut socket, "after startup").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(delta_text(&turn), "echo:after startup");
    {
        let requests = server.captured.lock().expect("the capture lock is healthy");
        assert_eq!(requests.len(), 1, "exactly one completion was dispatched");
        assert_eq!(requests[0]["model"], "claude-opus-4-6");
    }
    workbench.close().await;
    socket.close().await;
}
