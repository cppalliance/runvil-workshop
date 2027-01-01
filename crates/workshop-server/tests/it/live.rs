//! Exercise the full chat protocol against a scripted loopback Runvil Gateway.
//! These tests run by default. The desktop smoke tests use the same API.

#![expect(clippy::expect_used, reason = "fixture failures name their invariant")]

use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::StreamExt as _;
use runvil_host::client::{InferWireEvent, InferWireRequest, ROUTE_INFER, ROUTE_MODELS};
use runvil_types::{MessageRole, StreamBlockPosition, StreamDelta, StreamEvent};
use serde_json::json;
use tokio::sync::Notify;
use workshop_server::MountConfig;

use crate::agents::{answer, collect_turn, delta_text, next_wait};
use crate::common::{
    JsonSocket, RECV_TIMEOUT, call_round, chat_config, connect_agents, echo_stream,
    gateway_sse_event, item_text, item_tool_call_id, launch, provider_models, spawn_direct_router,
    spawn_provider, trailing_input_text,
};

const MODEL: &str = "smoke";
const READ: &str = "Read /mnt/host/greeting.txt";

/// The model can only recall the earlier user message or a tool result if
/// Workshop actually sent it on the wire.
async fn complete(Json(request): Json<InferWireRequest>) -> Response {
    assert_eq!(request.request.model().name(), MODEL);
    assert!(request.stream);
    let messages = request.request.messages();
    let last = messages.last().expect("operator input or tool result");
    let text = trailing_input_text(&request);
    match (last.role(), text.as_str()) {
        (MessageRole::User, "Recall my introduction") => {
            let first = messages
                .iter()
                .find(|m| m.role() == MessageRole::User)
                .expect("first input");
            echo_stream(MODEL, &first.visible_text())
        }
        (MessageRole::User, READ) => call_round(
            MODEL,
            "read_1",
            "Read",
            &json!({"path":"/mnt/host/greeting.txt"}),
        ),
        (MessageRole::Tool, _) => {
            assert_eq!(item_tool_call_id(last), Some("read_1"));
            echo_stream(MODEL, &item_text(last))
        }
        _ => echo_stream(MODEL, &text),
    }
}

pub(crate) async fn local_provider() -> String {
    spawn_provider(
        get(|| async { Json(provider_models(&[MODEL])) }),
        post(complete),
    )
    .await
}

pub(crate) async fn launch_chat(base: &str) -> (JsonSocket, String) {
    let mut socket = connect_agents(base).await;
    let id = launch(&mut socket).await;
    next_wait(&mut socket).await;
    (socket, id)
}

#[tokio::test]
async fn provider_requires_authentication_and_workshop_streams_the_reply() {
    let root = local_provider().await;
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client");
    for request in [
        client.get(format!("{root}{ROUTE_MODELS}")),
        client.post(format!("{root}{ROUTE_INFER}")).json(&json!({})),
    ] {
        assert_eq!(
            request.send().await.expect("gateway").status(),
            StatusCode::UNAUTHORIZED
        );
    }

    let dir = tempfile::tempdir().expect("state");
    let (_state, base) = spawn_direct_router(&chat_config(dir.path()), &root).await;
    let (mut socket, _) = launch_chat(&base).await;
    answer(&mut socket, "Say hello.").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(delta_text(&turn), "echo:Say hello.");
    assert_eq!(
        turn.events.last().expect("answer")["event"]["content"],
        "echo:Say hello."
    );
    next_wait(&mut socket).await;
    socket.close().await;
}

#[tokio::test]
async fn the_model_reads_a_mounted_file_and_replies_with_the_tool_result() {
    let mounted = tempfile::tempdir().expect("mount");
    let file = mounted.path().join("greeting.txt");
    std::fs::write(&file, "hello-from-mount").expect("mounted greeting");
    let dir = tempfile::tempdir().expect("state");
    let mut config = chat_config(dir.path());
    config.agents.mounts.push(MountConfig {
        source: mounted.path().into(),
        at: "/mnt/host".into(),
    });
    let (_state, base) = spawn_direct_router(&config, &local_provider().await).await;
    let (mut socket, _) = launch_chat(&base).await;
    answer(&mut socket, READ).await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(turn.events[1]["event"]["kind"], "tool_call");
    let result = &turn.events[2]["event"];
    assert_eq!(result["kind"], "tool_call_update");
    assert_eq!(result["tool_call_id"], "read_1");
    assert_eq!(result["content"], "hello-from-mount");
    assert_eq!(delta_text(&turn), "echo:hello-from-mount");
    assert_eq!(
        std::fs::read_to_string(file).expect("original"),
        "hello-from-mount"
    );
    socket.close().await;
}

#[tokio::test]
async fn a_reattached_chat_recalls_the_first_turn_and_discards() {
    let dir = tempfile::tempdir().expect("state");
    let (state, base) =
        spawn_direct_router(&chat_config(dir.path()), &local_provider().await).await;
    let (mut socket, session) = launch_chat(&base).await;
    answer(&mut socket, "Hi, I'm Sam.").await;
    let first = collect_turn(&mut socket).await;
    let pending = next_wait(&mut socket).await;
    socket.send_json(&json!({"type":"close"})).await;
    socket.send_json(&json!({"type":"list"})).await;
    let list = socket
        .recv_until(RECV_TIMEOUT, |f| f["type"] == "agents")
        .await;
    assert_eq!(
        list["resumable"],
        json!([{"session":session,"agent":"chat","title":"Hi, I'm Sam."}])
    );
    socket.close().await;
    assert!(state.agents().active(&session).is_some());

    let mut resumed = connect_agents(&base).await;
    resumed
        .send_json(&json!({"type":"resume","session":session}))
        .await;
    assert_eq!(resumed.recv_json().await["session"], session);
    assert_eq!(collect_turn(&mut resumed).await.events, first.events);
    assert_eq!(next_wait(&mut resumed).await, pending);
    answer(&mut resumed, "Recall my introduction").await;
    assert_eq!(
        delta_text(&collect_turn(&mut resumed).await),
        "echo:Hi, I'm Sam."
    );
    next_wait(&mut resumed).await;
    resumed
        .send_json(&json!({"type":"discard","session":session}))
        .await;
    let discarded = resumed
        .recv_until(RECV_TIMEOUT, |f| f["type"] != "agents")
        .await;
    assert_eq!(discarded, json!({"type":"discarded","session":session}));
    let mut check = JsonSocket::connect(&format!("{base}/agents/ws")).await;
    assert_eq!(check.recv_json().await["resumable"], json!([]));
    check.close().await;
    resumed.close().await;
}

#[tokio::test]
async fn losing_the_provider_mid_stream_reports_failure_and_chat_waits_again() {
    let disconnect = Arc::new(Notify::new());
    let stop = Arc::clone(&disconnect);
    let provider = spawn_provider(
        get(|| async { Json(provider_models(&[MODEL])) }),
        post(move |request: Json<InferWireRequest>| async move {
            if request.request.messages().len() != 1
                || request.request.messages()[0].visible_text() != "interrupt"
            {
                return complete(request).await;
            }
            let opening = gateway_sse_event(&InferWireEvent::Event(StreamEvent::BlockDelta {
                at: StreamBlockPosition {
                    message: 0,
                    block: 0,
                },
                piece: StreamDelta::Text("partial".to_owned()),
            }));
            let stream = futures_util::stream::iter([Ok(opening)]).chain(
                futures_util::stream::once(async move {
                    stop.notified().await;
                    Err(std::io::Error::other("gateway disconnected"))
                }),
            );
            (
                [(header::CONTENT_TYPE, "text/event-stream")],
                Body::from_stream(stream),
            )
                .into_response()
        }),
    )
    .await;
    let dir = tempfile::tempdir().expect("state");
    let (_state, base) = spawn_direct_router(&chat_config(dir.path()), &provider).await;
    let (mut socket, _) = launch_chat(&base).await;
    answer(&mut socket, "interrupt").await;
    let partial = socket
        .recv_until(RECV_TIMEOUT, |f| f["type"] == "agent_delta")
        .await;
    assert_eq!(partial["content"], "partial");
    disconnect.notify_one();
    let error = socket
        .recv_until(RECV_TIMEOUT, |frame| {
            assert_ne!(frame["event"]["kind"], "agent_message", "{frame}");
            frame["type"] == "error"
        })
        .await;
    assert!(
        error["message"]
            .as_str()
            .expect("failure")
            .contains("Model turn failed")
    );
    next_wait(&mut socket).await;
    answer(&mut socket, "again").await;
    let retry = collect_turn(&mut socket).await;
    assert_eq!(delta_text(&retry), "echo:interrupt\n\nagain");
    socket.close().await;
}
