//! The HTTP refresh and socket picker must agree even when the Gateway is down.

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tower::ServiceExt as _;

use crate::app::test_helpers::{body_bytes, config_for, state_for};
use crate::{AppState, fixtures, router};

async fn refresh(state: &AppState) -> (StatusCode, Value) {
    let request = Request::builder()
        .uri("/v1/models")
        .header("host", "127.0.0.1")
        .body(Body::empty())
        .unwrap();
    let response = router(state.clone()).oneshot(request).await.unwrap();
    (
        response.status(),
        serde_json::from_slice(&body_bytes(response).await).unwrap(),
    )
}

#[tokio::test]
async fn http_refresh_publishes_only_direct_chat_models() {
    let upstream = Router::new().route(
        "/v1/models",
        get(|headers: HeaderMap| async move {
            assert_eq!(headers["authorization"], "Bearer mock-direct-key");
            Json(json!({"data":[{"id":"team/model","private":"mock-direct-key"}]}))
        }),
    );
    let root = fixtures::spawn_gateway(upstream).await;
    let dir = tempfile::TempDir::new().unwrap();
    let config = config_for("http://127.0.0.1:1", dir.path());
    let state = fixtures::state_with_direct(&config, &format!("{root}/v1"), "mock-direct-key")
        .await
        .unwrap();
    assert_eq!(
        state.menu().latest().unwrap().selected_model.as_deref(),
        Some("openai/team/model")
    );
    state.health().publish(false);
    state
        .menu()
        .set_selected("openai-responses/team/model")
        .unwrap();
    let (status, body) = refresh(&state).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], "list");
    assert_eq!(
        body["data"],
        json!(state.catalog().latest().unwrap().models)
    );
    assert!(!body.to_string().contains("mock-direct-key"));
    let snapshot = state.menu().latest().unwrap();
    assert!(snapshot.chat_ready);
    assert_eq!(
        snapshot.selected_model.as_deref(),
        Some("openai-responses/team/model")
    );
}

#[tokio::test]
async fn empty_fixture_handles_login_and_socket_retry_without_os_credentials() {
    let (state, _dir) = state_for("http://127.0.0.1:1");
    let (status, body) = refresh(&state).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "models_unavailable");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("runvil login") && message.contains("Refresh models"));
    assert!(!state.menu().latest().unwrap().chat_ready);

    // Keep the registration guards alive as the real serving loop does.
    let (addr, _task) = workshop_support::fixtures::serve(router(state.clone())).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    ws.send(Message::Text(
        json!({"type":"refresh_models","id":9}).to_string().into(),
    ))
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let frame = ws.next().await.unwrap().unwrap();
            let value: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if value["id"] == 9 {
                assert_eq!(value["type"], "error");
                assert_eq!(value["message"], message);
                break;
            }
        }
    })
    .await
    .unwrap();
}
