//! Gateway replacement must leave a live chat on its direct provider.

use workshop_server::fixtures::{gateway_updater, replace_gateway, spawn_gateway};

use super::*;

fn recording_completions(requests: Arc<Mutex<Vec<serde_json::Value>>>) -> MethodRouter {
    post(move |body: String| async move {
        record_request(&requests, &body);
        echo_completions(body).await
    })
}

#[tokio::test]
async fn replacing_the_gateway_preserves_the_wait_and_direct_provider() {
    let original_requests = Arc::new(Mutex::new(Vec::new()));
    let original = agent_provider(recording_completions(Arc::clone(&original_requests))).await;
    let (base, _dir, state) = spawn_agent_server_for_provider(original).await;
    let mut socket = connect(&base).await;
    let session = launch(&mut socket).await;
    next_wait(&mut socket).await;
    let original_chat = state.agents().active(&session).expect("ready chat");

    let replacement_requests = Arc::new(Mutex::new(Vec::new()));
    let replacement = spawn_gateway(Router::new().route(
        "/v1/chat/completions",
        recording_completions(Arc::clone(&replacement_requests)),
    ))
    .await;
    replace_gateway(&gateway_updater(&state), &replacement, "replacement-key")
        .expect("Gateway replacement publishes");

    // The chat still waits on its inbox, so the next message answers it.
    answer(&mut socket, "after replacement").await;
    let reply = socket
        .recv_until(Duration::from_secs(10), |frame| {
            assert_ne!(
                frame["type"], "error",
                "no error frame may come between: {frame}"
            );
            assert!(
                !is_awaiting(frame),
                "the chat answers the message before it waits again: {frame}"
            );
            frame["type"] == "agent_event" && frame["event"]["kind"] == "agent_message"
        })
        .await;
    assert_eq!(reply["event"]["content"], "echo:after replacement");
    assert!(
        replacement_requests
            .lock()
            .expect("the request capture lock is healthy")
            .is_empty(),
        "chat bypasses the Gateway"
    );
    {
        let requests = original_requests
            .lock()
            .expect("the request capture lock is healthy");
        assert_eq!(
            requests.len(),
            1,
            "the original provider serves the next round with its own key"
        );
        assert_eq!(requests[0]["model"], "test-model");
    }
    assert_eq!(
        state.agents().active(&session),
        Some(original_chat),
        "the replacement keeps the original chat"
    );
    socket.close().await;
}
