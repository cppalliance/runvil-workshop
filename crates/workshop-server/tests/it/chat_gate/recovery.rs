//! Recovery gates: failed discovery, a failed completion and the loss of
//! a selected model while chat waits.

use super::*;

#[tokio::test]
async fn a_live_chat_survives_failed_discovery_and_recovers_after_refresh() {
    let server = spawn_chat_server(&["test-model"]).await;
    let mut socket = connect_chat(&server.ws_base).await;
    let session = launch_chat(&mut socket).await;
    next_wait(&mut socket).await;
    let original_chat = server.state.agents().active(&session).expect("ready chat");

    server.set_listing(provider_models(&[]));
    let failure = server.refresh(StatusCode::SERVICE_UNAVAILABLE).await;
    answer(&mut socket, "during outage").await;
    let error = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "error")
        .await;
    assert_eq!(error["message"], failure["error"]["message"]);
    assert!(
        error["message"]
            .as_str()
            .expect("diagnostic")
            .contains("Refresh models")
    );
    next_wait(&mut socket).await;
    assert!(server.captured.lock().expect("captures").is_empty());

    server.set_listing(provider_models(&["replacement"]));
    let refreshed = server.refresh(StatusCode::OK).await;
    assert_eq!(refreshed["data"][0]["id"], "openai/replacement");
    answer(&mut socket, "after recovery").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(delta_text(&turn), "echo:during outage\n\nafter recovery");
    {
        let requests = server.captured.lock().expect("captures");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].request.model().name(), "replacement");
    }
    assert_eq!(
        server.state.agents().active(&session),
        Some(original_chat),
        "the replacement keeps the original chat"
    );
    socket.close().await;
}

/// GATE 6 - error survival. A failed completion surfaces an error to
/// the operator and the chat keeps working.
#[tokio::test]
async fn gate_model_failure_surfaces_an_error_and_the_next_input_works() {
    let server = spawn_chat_server(&["test-model"]).await;
    let mut socket = connect_chat(&server.ws_base).await;
    let _session = launch_chat(&mut socket).await;

    next_wait(&mut socket).await;
    answer(&mut socket, "fail").await;
    let error = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "error")
        .await;
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("Model turn failed")),
        "the failed model call surfaces as an error frame naming the boundary: {error}"
    );

    // The failed input stays in history. Chat Completions joins consecutive
    // user messages with a blank line.
    next_wait(&mut socket).await;
    answer(&mut socket, "recovered").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(
        delta_text(&turn),
        "echo:fail\n\nrecovered",
        "the next input still works after the failure, with the failed input retained"
    );
    let reply = turn.events.last().expect("the recovery turn completes");
    assert_eq!(reply["event"]["content"], "echo:fail\n\nrecovered");
    socket.close().await;
}

/// GATE 7 - if refresh removes the menu pick, the first available model
/// takes over. Switching back keeps the same transcript and model history.
#[tokio::test]
async fn gate_selection_loss_uses_the_new_default_and_preserves_history() {
    let server = spawn_chat_server(&["test-model"]).await;
    let mut socket = connect_chat(&server.ws_base).await;
    let session = launch_chat(&mut socket).await;

    next_wait(&mut socket).await;
    server.set_listing(provider_models(&["fallback"]));
    let refreshed = server.refresh(StatusCode::OK).await;
    assert_eq!(refreshed["data"][0]["id"], "openai/fallback");
    assert!(
        server
            .state
            .menu()
            .set_selected("openai/test-model")
            .is_err()
    );
    answer(&mut socket, "after loss").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(delta_text(&turn), "echo:after loss");
    assert!(
        server.state.agents().active(&session).is_some(),
        "the launched session remains registered"
    );

    server.set_listing(provider_models(&["fallback", "test-model"]));
    server.refresh(StatusCode::OK).await;
    server
        .state
        .menu()
        .set_selected("openai/test-model")
        .expect("the retained model can be selected for recovery");
    next_wait(&mut socket).await;
    answer(&mut socket, "recovered after selection").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(
        delta_text(&turn),
        "echo:recovered after selection",
        "the same run answers the next input on the restored selection"
    );
    {
        let requests = server.captured.lock().expect("the capture lock is healthy");
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].request.model().name(), "fallback");
        assert_eq!(requests[1].request.model().name(), "test-model");
        assert_eq!(
            role_content_pairs(&requests[1]),
            vec![
                pair("user", "after loss"),
                pair("assistant", "echo:after loss"),
                pair("user", "recovered after selection"),
            ],
            "the same run retains its message list across the selection loss"
        );
    }
    socket.close().await;
}
