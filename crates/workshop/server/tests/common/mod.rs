//! Shared helpers for the workshop server integration tests: an in-process
//! spawn fixture over [`workshop_server::spawn`], a router-level fixture
//! over composed state, a loopback OpenAI provider, a typed JSON
//! WebSocket client over tokio-tungstenite, and the
//! `/agents/ws` connect-and-launch pair.

// clippy.toml's allow-expect-in-tests covers #[test] functions and
// #[cfg(test)] modules only, not integration-test helpers; failing a test
// by panicking with the invariant named is exactly what these are for.
#![expect(
    clippy::expect_used,
    reason = "test helpers fail by panicking with the invariant named"
)]

use std::path::Path;
use std::time::Duration;

use axum::Router;
use axum::http::{StatusCode, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::MethodRouter;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use workshop_server::fixtures::state_with_direct;
use workshop_server::{AgentsConfig, AppState, Config, ServerConfig, ServerHandle, router};

/// How long one frame read may take before the test fails: generous enough
/// for a slow CI runner, far below any test's own deadline.
pub(crate) const RECV_TIMEOUT: Duration = Duration::from_secs(10);

/// A workshop server spawned in-process for one test, anchoring its state
/// in a tempdir that lives as long as the fixture.
///
/// Dropping the fixture shuts the server down and waits for its thread, so
/// every state file is closed before the tempdir is deleted.
pub(crate) struct TestServer {
    handle: Option<ServerHandle>,
    /// Held as an `Option` only so [`TestServer::shutdown_keeping_state_dir`]
    /// can move it out past the `Drop` impl; it is `Some` until then.
    state_dir: Option<tempfile::TempDir>,
}

impl TestServer {
    /// Start the full serving loop with an isolated state directory.
    pub(crate) fn spawn() -> Self {
        Self::spawn_in(tempfile::TempDir::new().expect("tempdir"))
    }

    /// Reuse the directory returned by [`TestServer::shutdown_keeping_state_dir`].
    pub(crate) fn spawn_in(state_dir: tempfile::TempDir) -> Self {
        let handle = workshop_server::spawn(test_config(state_dir.path()))
            .expect("the workshop server spawns");
        Self {
            handle: Some(handle),
            state_dir: Some(state_dir),
        }
    }

    /// The state directory this server persists into.
    pub(crate) fn state_dir(&self) -> &std::path::Path {
        self.state_dir
            .as_ref()
            .expect("the state dir is held until shutdown")
            .path()
    }

    /// Shuts the server down, waits for its thread, and hands back the
    /// state directory intact so a second server can boot over it.
    pub(crate) fn shutdown_keeping_state_dir(mut self) -> tempfile::TempDir {
        if let Some(handle) = self.handle.take() {
            handle.shutdown().expect("the server shuts down cleanly");
        }
        self.state_dir
            .take()
            .expect("the state dir is held until shutdown")
    }

    /// The `ws://` URL of `path` on this server.
    pub(crate) fn ws_url(&self, path: &str) -> String {
        let url = self
            .handle
            .as_ref()
            .expect("the handle is held until drop")
            .url();
        let rest = url
            .strip_prefix("http")
            .expect("the server URL scheme is http");
        format!("ws{rest}{path}")
    }

    /// The `http://` URL of `path` on this server.
    pub(crate) fn http_url(&self, path: &str) -> String {
        format!(
            "{}{path}",
            self.handle
                .as_ref()
                .expect("the handle is held until drop")
                .url()
        )
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            // A failed shutdown must not double-panic a failing test.
            let _ = handle.shutdown();
        }
    }
}

/// Each test owns its loopback port and its state directory.
pub(crate) fn test_config(state_dir: &Path) -> Config {
    Config {
        server: ServerConfig {
            bind: "127.0.0.1:0".into(),
            state_dir: state_dir.to_path_buf(),
        },
        agents: AgentsConfig::default(),
    }
}

/// Composes state from `config` and binds the full workshop router over
/// it without starting background tasks. The fixture build uses an
/// empty credential store.
pub(crate) async fn spawn_router(config: &Config) -> (AppState, String) {
    let state = AppState::new(config).expect("state builds in tests");
    let base = serve_router(&state).await;
    (state, base)
}

/// Binds the full workshop router over `state` on a free loopback port
/// and returns the server's `ws://` base URL.
pub(crate) async fn serve_router(state: &AppState) -> String {
    let (addr, _handle) = workshop_support::fixtures::serve(router(state.clone())).await;
    format!("ws://{addr}")
}

/// Chat tests use the same statically linked Plugins as the desktop program.
pub(crate) fn chat_config(state_dir: &Path) -> Config {
    test_config(state_dir)
}

pub(crate) const PROVIDER_KEY: &str = "mock-direct-key";

/// Start the full router with an in-memory login and real model discovery.
pub(crate) async fn spawn_direct_router(config: &Config, base_url: &str) -> (AppState, String) {
    let state = state_with_direct(config, base_url, PROVIDER_KEY)
        .await
        .expect("the fixture provider lists chat models");
    let base = serve_router(&state).await;
    (state, base)
}

/// Both discovery and inference must authenticate with the fixture login.
async fn authorize_provider(
    request: axum::extract::Request,
    next: middleware::Next,
) -> Result<Response, StatusCode> {
    if request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        == Some(PROVIDER_KEY)
    {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

/// Serve only OpenAI's model listing and chat completions on loopback.
pub(crate) async fn spawn_provider(models: MethodRouter, completions: MethodRouter) -> String {
    let provider = Router::new()
        .route("/v1/models", models)
        .route("/v1/chat/completions", completions)
        .layer(middleware::from_fn(authorize_provider));
    let origin = workshop_server::fixtures::spawn_provider(provider).await;
    format!("{origin}/v1")
}

/// The provider lists upstream names. Workshop adds the route prefix.
pub(crate) fn provider_models(ids: &[&str]) -> serde_json::Value {
    let data: Vec<_> = ids
        .iter()
        .map(|id| json!({"id": id, "object": "model", "context": 200_000}))
        .collect();
    json!({"object": "list", "data": data})
}

/// One SSE data line holding `event`.
pub(crate) fn sse_line(event: &serde_json::Value) -> String {
    format!("data: {event}\n\n")
}

/// One streaming chunk in OpenAI's format, attributed to `model`.
pub(crate) fn sse_chunk(
    model: &str,
    delta: &serde_json::Value,
    finish: &serde_json::Value,
) -> serde_json::Value {
    json!({
        "id": "chatcmpl-fixture",
        "object": "chat.completion.chunk",
        "created": 1,
        "model": model,
        "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }],
    })
}

/// Streams `echo:<text>` as an SSE completion attributed to `model`: a
/// reasoning chunk, the content split across two chunks, the finish
/// chunk, and the `[DONE]` sentinel - so a turn provably yields multiple
/// live deltas.
pub(crate) fn echo_stream(model: &str, text: &str) -> Response {
    let null = serde_json::Value::Null;
    let reply = format!("echo:{text}");
    let mut middle = reply.len() / 2;
    while !reply.is_char_boundary(middle) {
        middle -= 1;
    }
    let (first, second) = reply.split_at(middle);
    let mut sse = String::new();
    for event in [
        sse_chunk(model, &json!({ "role": "assistant" }), &null),
        sse_chunk(model, &json!({ "reasoning_content": "mm" }), &null),
        sse_chunk(model, &json!({ "content": first }), &null),
        sse_chunk(model, &json!({ "content": second }), &null),
        sse_chunk(model, &json!({}), &json!("stop")),
    ] {
        sse.push_str(&sse_line(&event));
    }
    sse.push_str("data: [DONE]\n\n");
    ([(header::CONTENT_TYPE, "text/event-stream")], sse).into_response()
}

/// A single function call, streamed in the provider's Chat Completions format.
pub(crate) fn call_round(
    model: &str,
    id: &str,
    name: &str,
    arguments: &serde_json::Value,
) -> Response {
    let null = serde_json::Value::Null;
    let call = json!({ "tool_calls": [{
        "index": 0, "id": id, "type": "function",
        "function": { "name": name, "arguments": arguments.to_string() },
    }] });
    let mut sse = String::new();
    for event in [
        sse_chunk(model, &json!({ "role": "assistant" }), &null),
        sse_chunk(model, &call, &null),
        sse_chunk(model, &json!({}), &json!("tool_calls")),
    ] {
        sse.push_str(&sse_line(&event));
    }
    sse.push_str("data: [DONE]\n\n");
    ([(header::CONTENT_TYPE, "text/event-stream")], sse).into_response()
}

/// A typed JSON WebSocket client: JSON and control frames out, JSON frames
/// in, every receive bounded by a timeout.
pub(crate) struct JsonSocket {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl JsonSocket {
    /// Connects to a `ws://` URL.
    pub(crate) async fn connect(url: &str) -> Self {
        let (socket, _) = tokio_tungstenite::connect_async(url)
            .await
            .expect("the WebSocket connects");
        Self { socket }
    }

    /// Sends one JSON value as a text frame.
    pub(crate) async fn send_json(&mut self, value: &serde_json::Value) {
        self.send_text(&value.to_string()).await;
    }

    /// Sends one raw text frame, for control messages and malformed input.
    pub(crate) async fn send_text(&mut self, text: &str) {
        self.socket
            .send(Message::Text(text.to_string().into()))
            .await
            .expect("the text frame is sent");
    }

    /// Receives the next text frame and parses it as JSON, failing after
    /// [`RECV_TIMEOUT`].
    pub(crate) async fn recv_json(&mut self) -> serde_json::Value {
        self.recv_json_within(RECV_TIMEOUT).await
    }

    /// Receives the next text frame and parses it as JSON, failing after
    /// `deadline`.
    async fn recv_json_within(&mut self, deadline: Duration) -> serde_json::Value {
        let message = tokio::time::timeout(deadline, self.socket.next())
            .await
            .expect("a frame arrives within the deadline")
            .expect("the socket is open")
            .expect("the frame is not a socket error");
        let text = message.into_text().expect("the frame is text");
        serde_json::from_str(&text).expect("the frame is JSON")
    }

    /// Receives frames until `keep` accepts one, failing after `deadline`.
    pub(crate) async fn recv_until(
        &mut self,
        deadline: Duration,
        keep: impl Fn(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        tokio::time::timeout(deadline, async {
            loop {
                let frame = self.recv_json_within(deadline).await;
                if keep(&frame) {
                    break frame;
                }
            }
        })
        .await
        .expect("a matching frame arrives within the deadline")
    }

    /// Receives frames until `keep` accepts one, returning every frame read
    /// (the accepted frame last), failing after `deadline`.
    pub(crate) async fn recv_frames_until(
        &mut self,
        deadline: Duration,
        keep: impl Fn(&serde_json::Value) -> bool,
    ) -> Vec<serde_json::Value> {
        tokio::time::timeout(deadline, async {
            let mut frames = Vec::new();
            loop {
                let frame = self.recv_json_within(deadline).await;
                let found = keep(&frame);
                frames.push(frame);
                if found {
                    break frames;
                }
            }
        })
        .await
        .expect("a matching frame arrives within the deadline")
    }

    /// Closes the socket with the normal close handshake.
    pub(crate) async fn close(mut self) {
        self.socket.close(None).await.expect("the socket closes");
    }
}

/// A new socket lists the chats available in this server.
pub(crate) async fn connect_agents(base: &str) -> JsonSocket {
    let mut socket = JsonSocket::connect(&format!("{base}/agents/ws")).await;
    let frame = socket.recv_json().await;
    assert_eq!(frame["type"], "agents");
    assert!(frame["resumable"].is_array());
    assert!(
        frame.get("agents").is_none(),
        "the panel does not discover prompts"
    );
    socket
}

/// Start the fixed chat and return its session id.
pub(crate) async fn launch(socket: &mut JsonSocket) -> String {
    socket
        .send_json(&json!({ "type": "launch", "agent": "chat" }))
        .await;
    let frame = socket
        .recv_until(RECV_TIMEOUT, |frame| frame["type"] != "agents")
        .await;
    assert_eq!(
        frame["type"], "agent_session",
        "launch acknowledged: {frame}"
    );
    assert_eq!(frame["agent"], "chat");
    frame["session"]
        .as_str()
        .expect("the acknowledgment includes the session id")
        .to_owned()
}
