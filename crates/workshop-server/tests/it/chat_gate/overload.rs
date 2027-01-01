//! The stop gate: a stop mid-generation returns to waiting without an
//! error, and the run keeps its conversation.

use super::*;

/// GATE 5 - stop. The stop button kills generation mid-stream without
/// an error, and the chat is immediately usable again with the
/// conversation so far.
#[tokio::test]
async fn gate_cancel_mid_generation_returns_to_waiting_and_next_input_works() {
    let server = spawn_chat_server(&["test-model"]).await;
    let mut socket = connect_chat(&server.ws_base).await;
    let session = launch_chat(&mut socket).await;

    next_wait(&mut socket).await;
    let run = server
        .state
        .agents()
        .active(&session)
        .expect("the chat's run has begun");
    answer(&mut socket, "hang").await;
    // Generation is provably live: a text chunk of the never-finishing
    // stream has reached the wire.
    let delta = socket
        .recv_until(Duration::from_secs(10), |frame| {
            assert_ne!(
                frame["type"], "error",
                "the hanging turn is not an error: {frame}"
            );
            frame["type"] == "agent_delta" && frame["kind"] == "text"
        })
        .await;
    assert_eq!(delta["content"], "nev");

    socket.send_json(&json!({ "type": "cancel" })).await;

    // Cancel drops this round and the driver waits again. next_wait
    // rejects any intervening error.
    next_wait(&mut socket).await;
    assert_eq!(
        server.state.agents().active(&session),
        Some(run),
        "the chat waits again in the same run: the stop dropped only its round"
    );
    answer(&mut socket, "after cancel").await;
    let turn = collect_turn(&mut socket).await;
    assert!(
        turn.deltas
            .iter()
            .all(|frame| frame["reply"] != delta["reply"])
    );
    assert_eq!(
        delta_text(&turn),
        "echo:hang\n\nafter cancel",
        "the next input after a mid-generation stop runs a full turn"
    );
    assert!(
        turn.events
            .iter()
            .all(|event| event["event"]["content"] != "echo:hang"),
        "the stopped generation never completes into a reply"
    );
    {
        let requests = server.captured.lock().expect("the capture lock is healthy");
        assert_eq!(requests.len(), 2, "the stopped round and the next one");
        assert_eq!(
            role_content_pairs(&requests[1]),
            vec![pair("user", "hang"), pair("user", "after cancel")],
            "the next round's request holds the earlier turn: the stopped \
             input stays in the retained message list beside the new one"
        );
    }
    socket.close().await;
}

#[tokio::test]
async fn closing_the_last_tab_stops_generation_but_keeps_the_chat() {
    let server = spawn_chat_server(&["test-model"]).await;
    let mut socket = connect_chat(&server.ws_base).await;
    let session = launch_chat(&mut socket).await;
    let opening = next_wait(&mut socket).await;
    answer(&mut socket, "hang").await;
    socket
        .recv_until(Duration::from_secs(10), |frame| {
            frame["type"] == "agent_delta"
        })
        .await;

    socket.send_json(&json!({ "type": "close" })).await;
    socket
        .send_json(&json!({ "type": "resume", "session": session }))
        .await;
    let ack = socket
        .recv_until(Duration::from_secs(10), |frame| {
            frame["type"] == "agent_session" || frame["type"] == "error"
        })
        .await;
    assert_eq!(ack["session"], session);
    assert_eq!(next_wait(&mut socket).await, opening);
    let waiting = next_wait(&mut socket).await;
    assert_eq!(waiting["index"], 2, "the interrupted turn has no reply");
    answer(&mut socket, "after close").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(delta_text(&turn), "echo:hang\n\nafter close");
    assert_eq!(server.captured.lock().expect("request lock").len(), 2);
    socket.close().await;
}
