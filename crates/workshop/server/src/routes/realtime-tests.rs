//! Exercise the Workshop handshake policy and the UI wire fixtures against
//! a live local dictation server.

use std::time::Duration;

use axum::http::StatusCode;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::Value;
use tokio_tungstenite::tungstenite::Error as SocketError;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

use crate::app::test_helpers::config_for;

#[path = "realtime-origin-tests.rs"]
mod origin;

/// Builds a `/v1/realtime` upgrade request with an optional `Origin` and an
/// optional requested subprotocol.
fn request_with(
    base: &str,
    origin: Option<&str>,
    subprotocol: Option<&str>,
) -> tokio_tungstenite::tungstenite::http::Request<()> {
    let address = base
        .strip_prefix("http://")
        .expect("the server URL is http");
    let mut request = format!("ws://{address}/v1/realtime")
        .into_client_request()
        .expect("the WebSocket request builds");
    if let Some(origin) = origin {
        request.headers_mut().insert(
            "origin",
            origin
                .parse()
                .expect("the test Origin is a valid header value"),
        );
    }
    if let Some(subprotocol) = subprotocol {
        request.headers_mut().insert(
            "sec-websocket-protocol",
            subprotocol
                .parse()
                .expect("the test subprotocol is a valid header value"),
        );
    }
    request
}

/// Runs the handshake and returns the HTTP response that refused it.
async fn refused_response(
    request: tokio_tungstenite::tungstenite::http::Request<()>,
) -> tokio_tungstenite::tungstenite::http::Response<Option<Vec<u8>>> {
    let error = tokio_tungstenite::connect_async(request)
        .await
        .expect_err("the WebSocket handshake is refused");
    let SocketError::Http(response) = error else {
        panic!("the refusal is an HTTP response, got {error:?}");
    };
    *response
}

#[tokio::test]
async fn a_foreign_origin_is_refused_with_an_empty_forbidden_body() {
    let state_dir = tempfile::TempDir::new().expect("tempdir");
    let mut config = config_for("http://127.0.0.1:1", state_dir.path());
    config.server.bind = "127.0.0.1:0".to_string();
    let server = crate::serve::spawn_resolved(config).expect("server spawns");

    let response = refused_response(request_with(
        server.url(),
        Some("https://evil.example"),
        None,
    ))
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(
        response.body().as_deref().is_none_or(<[u8]>::is_empty),
        "the refusal body is empty"
    );

    server.shutdown().expect("graceful shutdown succeeds");
}

#[tokio::test]
async fn a_requested_subprotocol_is_refused_with_an_empty_bad_request_body() {
    let state_dir = tempfile::TempDir::new().expect("tempdir");
    let mut config = config_for("http://127.0.0.1:1", state_dir.path());
    config.server.bind = "127.0.0.1:0".to_string();
    let server = crate::serve::spawn_resolved(config).expect("server spawns");

    let response = refused_response(request_with(server.url(), None, Some("realtime"))).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(
        response.body().as_deref().is_none_or(<[u8]>::is_empty),
        "the refusal body is empty"
    );

    server.shutdown().expect("graceful shutdown succeeds");
}

#[tokio::test]
async fn only_an_approved_upgrade_requests_local_dictation() {
    let state = super::Dictation::default();
    let (address, server) = workshop_support::fixtures::serve(state.router()).await;
    let base = format!("http://{address}");
    let foreign = request_with(&base, Some("http://localhost:9"), None);
    assert_eq!(
        refused_response(foreign).await.status(),
        StatusCode::FORBIDDEN
    );
    let protocol = request_with(&base, Some(&base), Some("realtime"));
    assert_eq!(
        refused_response(protocol).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert!(futures_util::poll!(std::pin::pin!(state.requested.notified())).is_pending());

    let approved = request_with(&base, Some(&base), None);
    assert_eq!(
        refused_response(approved).await.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(futures_util::poll!(std::pin::pin!(state.requested.notified())).is_ready());
    server.abort();
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect_when_ready(base: &str) -> Socket {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let request = request_with(base, Some(base), None);
            match tokio_tungstenite::connect_async(request).await {
                Ok((socket, _)) => return socket,
                Err(SocketError::Http(response))
                    if response.status() == StatusCode::SERVICE_UNAVAILABLE =>
                {
                    tokio::task::yield_now().await;
                }
                Err(error) => panic!("dictation handshake failed: {error}"),
            }
        }
    })
    .await
    .expect("models load")
}

async fn receive(socket: &mut Socket) -> Message {
    tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .expect("event deadline")
        .expect("open socket")
        .expect("valid frame")
}

async fn expect_event(socket: &mut Socket, kind: &str) -> Value {
    let frame = receive(socket).await;
    let event: Value = serde_json::from_str(frame.to_text().expect("text frame")).expect("JSON");
    assert_eq!(event["type"], kind, "{event}");
    event
}

async fn send(socket: &mut Socket, event: &Value) {
    socket
        .send(Message::Text(event.to_string().into()))
        .await
        .expect("client event");
}

#[tokio::test]
async fn local_dictation_handles_ui_events_and_closes_on_shutdown() {
    use runvil_speech::test_fixtures::{EnginePolicy, ScriptedDecoder, ScriptedModelFactory};

    let decoder = ScriptedDecoder::new();
    decoder.push_text("captured locally");
    let state = super::Dictation {
        speech: runvil_speech::SpeechEndpoint::new().with_scripted_initial_load(
            ScriptedModelFactory::new(ScriptedDecoder::new()).with_final(decoder),
            EnginePolicy::default(),
        ),
        ..super::Dictation::default()
    };
    let (address, server) = workshop_support::fixtures::serve(state.router()).await;
    let stop = state.start();
    let mut socket = connect_when_ready(&format!("http://{address}")).await;
    expect_event(&mut socket, "session.created").await;

    let client: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/realtime/client-events.json"
    ))
    .expect("UI client fixtures");
    // Each Base64 quartet pair decodes to three samples at half scale.
    let mut append = client["input_audio_buffer_append"].clone();
    append["audio"] = "AEAAQABA".repeat(8_000).into();
    send(&mut socket, &append).await;
    send(&mut socket, &client["input_audio_buffer_commit"]).await;
    expect_event(&mut socket, "input_audio_buffer.committed").await;
    expect_event(&mut socket, "conversation.item.created").await;
    let completed = expect_event(
        &mut socket,
        "conversation.item.input_audio_transcription.completed",
    )
    .await;
    assert_eq!(completed["transcript"], "captured locally");

    // Negotiate live hypotheses, then discard a new take.
    send(&mut socket, &client["session_update"]).await;
    let updated = expect_event(&mut socket, "session.updated").await;
    let requested = &client["session_update"]["session"];
    assert_eq!(updated["session"]["include"], requested["include"]);
    assert_eq!(updated["session"]["audio"], requested["audio"]);
    send(&mut socket, &client["input_audio_buffer_append"]).await;
    send(&mut socket, &client["input_audio_buffer_clear"]).await;
    expect_event(&mut socket, "input_audio_buffer.cleared").await;

    tokio::time::timeout(Duration::from_secs(5), stop.shutdown())
        .await
        .expect("shutdown drains an open socket");
    let Message::Close(Some(close)) = receive(&mut socket).await else {
        panic!("expected a close frame");
    };
    assert_eq!(u16::from(close.code), 1001);
    server.abort();
}
