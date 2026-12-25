//! Boot snapshots, unsolicited status updates and protocol refusals.

use workshop_protocol::{Activity, Severity, StatusBarUpdate};

use super::*;
use crate::common::TestServer;

#[tokio::test]
async fn a_new_connection_replays_the_missing_login_and_empty_picker() {
    // Use the actual serving loop here. The fixture build starts with
    // empty credentials and runs discovery on its own background task.
    let server = TestServer::spawn();
    let url = server.ws_url("/ws");
    let mut witness = JsonSocket::connect(&url).await;
    let unavailable = witness
        .recv_until(RECV_TIMEOUT, |frame| {
            frame["type"] == "status" && frame["label"] == "Models unavailable"
        })
        .await;
    assert_eq!(unavailable["busy"], false);
    assert_eq!(unavailable["severity"], "error");
    let message = unavailable["description"].as_str().expect("login guidance");
    assert!(message.contains("runvil login") && message.contains("Refresh models"));

    let mut late = JsonSocket::connect(&url).await;
    assert_eq!(late.recv_json().await, unavailable);
    assert_eq!(late.recv_json().await, json!({"type":"models","models":[]}));
    assert_eq!(
        late.recv_json().await,
        json!({"type":"workbench","selected":null,"chat_ready":false})
    );
    let error = late.recv_json().await;
    assert_eq!(error["type"], "error");
    assert_eq!(error["message"], message);
    late.close().await;
    witness.close().await;
}

#[tokio::test]
async fn a_status_push_is_live_and_retained_before_the_catalog_and_menu() {
    let (url, _dir, state) = spawn_session_server(two_models()).await;
    let mut socket = ready_socket(&url).await;
    state.status().emit(StatusBarUpdate {
        label: "Streaming response...".into(),
        description: "a chat response chunk".into(),
        busy: true,
        severity: Severity::Info,
        activity: Activity::Generating,
    });
    let update = json!({
        "type":"status", "label":"Streaming response...", "description":"a chat response chunk",
        "busy":true, "severity":"info", "activity":"generating"
    });
    assert_eq!(socket.recv_json().await, update);
    socket.close().await;

    state
        .menu()
        .set_selected("openai/team/beta")
        .expect("listed model");
    let mut late = JsonSocket::connect(&url).await;
    assert_eq!(late.recv_json().await, update);
    let catalog = late.recv_json().await;
    assert_eq!(catalog["type"], "models");
    assert_eq!(
        catalog["models"],
        json!(state.catalog().latest().expect("catalog").models)
    );
    assert_eq!(catalog["models"][0]["id"], "openai/alpha");
    assert_eq!(
        late.recv_json().await,
        json!({"type":"workbench","selected":"openai/team/beta","chat_ready":true})
    );
    late.close().await;
}

#[tokio::test]
async fn malformed_and_unknown_frames_are_refused_and_the_socket_survives() {
    let (url, _dir, _state) = spawn_session_server(two_models()).await;
    let mut socket = ready_socket(&url).await;
    socket.send_text("not json").await;
    let error = socket.recv_json().await;
    assert_eq!(error["type"], "error");
    assert!(
        error["message"]
            .as_str()
            .expect("reason")
            .contains("invalid JSON")
    );
    socket.send_json(&json!({"type":"chat","id":7})).await;
    let error = socket.recv_json().await;
    assert_eq!(error["type"], "error");
    assert_eq!(error["id"], 7);
    let message = error["message"].as_str().expect("reason");
    assert!(message.contains("select_model") && message.contains("refresh_models"));
    socket.send_json(&json!({"type":"refresh_models"})).await;
    let models = next_frame(&mut socket, "models").await;
    assert_eq!(models["models"][0]["id"], "openai/alpha");
    socket.close().await;
}
