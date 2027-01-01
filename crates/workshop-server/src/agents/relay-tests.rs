//! The HTTP refresh and socket picker share the gateway catalog.

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use runvil_host::client::{ModelsListResponse, ROUTE_MODELS};
use runvil_types::{ModelCatalog, ModelDescriptor, ModelId, ModelWorkload};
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
async fn http_refresh_publishes_only_gateway_chat_models() {
    let upstream = Router::new().route(
        ROUTE_MODELS,
        get(|headers: HeaderMap| async move {
            assert_eq!(headers[header::AUTHORIZATION], "Bearer mock-daemon-token");
            let catalog = ModelCatalog::new([
                ModelDescriptor::new(
                    ModelId::new("openai", "team/model").unwrap(),
                    "Chat",
                    None,
                    None,
                )
                .with_kind(ModelWorkload::Chat)
                .with_provider("openai"),
                ModelDescriptor::new(
                    ModelId::new("openai-responses", "team/model").unwrap(),
                    "Chat",
                    None,
                    None,
                )
                .with_kind(ModelWorkload::Chat)
                .with_provider("openai"),
                ModelDescriptor::new(
                    ModelId::new("openai", "embed").unwrap(),
                    "Embed",
                    None,
                    None,
                )
                .with_kind(ModelWorkload::Embedding)
                .with_provider("openai"),
            ])
            .unwrap();
            Json(ModelsListResponse::from_catalog(&catalog))
        }),
    );
    let root = fixtures::spawn_provider(upstream).await;
    let dir = tempfile::TempDir::new().unwrap();
    let config = config_for(dir.path());
    let state = fixtures::state_with_direct(&config, &root, "mock-daemon-token")
        .await
        .unwrap();
    assert_eq!(
        state.menu().latest().unwrap().selected_model.as_deref(),
        Some("openai/team/model")
    );
    state
        .menu()
        .set_selected("openai-responses/team/model")
        .unwrap();
    let (status, body) = refresh(&state).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], "list");
    assert_eq!(body["data"].as_array().unwrap().len(), 2);
    assert_eq!(
        body["data"],
        json!(state.catalog().latest().unwrap().models)
    );
    assert!(!body.to_string().contains("mock-daemon-token"));
    let snapshot = state.menu().latest().unwrap();
    assert!(snapshot.chat_ready);
    assert_eq!(
        snapshot.selected_model.as_deref(),
        Some("openai-responses/team/model")
    );
}

#[tokio::test]
async fn empty_fixture_handles_login_and_socket_retry_without_os_credentials() {
    let (state, _dir) = state_for();
    let (status, body) = refresh(&state).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "models_unavailable");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("runvil login") && message.contains("Refresh models"));
    assert!(!state.menu().latest().unwrap().chat_ready);

    // The router owns the final state handle, including the registration guards.
    let (addr, _task) = workshop_support::fixtures::serve(router(state)).await;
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
