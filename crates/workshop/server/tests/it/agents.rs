//! End-to-end agent-session tests over the `/agents/ws` socket: launch,
//! the full turn cycle with reply-id coalescing and indexed durable
//! frames, a message queued during a running turn, reconnect history, the
//! stop, conversation isolation, status-bus order, backoff reset, and
//! teardown - all in-process against a loopback OpenAI provider.

// clippy.toml's allow-expect-in-tests covers #[test] functions only, not
// the helpers they share; failing a test by panicking with the invariant
// named is exactly what these are for.
#![expect(
    clippy::expect_used,
    reason = "test helpers fail by panicking with the invariant named"
)]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::response::Response;
use axum::routing::{MethodRouter, get, post};
use serde_json::json;

use workshop_server::AppState;

use crate::common::{
    JsonSocket, chat_config, connect_agents, echo_stream, launch, provider_models,
    spawn_direct_router, spawn_provider,
};

/// Streams `echo:<last user message>` from `test-model` as an SSE
/// completion.
async fn echo_completions(body: String) -> Response {
    let body: serde_json::Value = serde_json::from_str(&body).expect("the request is JSON");
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["stream"], true);
    let text = body["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .and_then(|message| message["content"].as_str())
        .expect("the request includes a user message");
    echo_stream("test-model", text)
}

/// Include another model so that the selected slug differs from the default.
async fn agent_provider(completions: MethodRouter) -> String {
    spawn_provider(
        get(|| async { axum::Json(provider_models(&["model-a", "test-model"])) }),
        completions,
    )
    .await
}

/// Records one completion body for endpoint and binding assertions.
fn record_request(requests: &Mutex<Vec<serde_json::Value>>, body: &str) {
    requests
        .lock()
        .expect("the request capture lock is healthy")
        .push(serde_json::from_str(body).expect("the request is JSON"));
}

/// The built-in chat over an echoing provider with `openai/test-model` selected.
async fn spawn_agent_server() -> (String, tempfile::TempDir, AppState) {
    spawn_agent_server_for_provider(agent_provider(post(echo_completions)).await).await
}

async fn spawn_agent_server_for_provider(
    base_url: String,
) -> (String, tempfile::TempDir, AppState) {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let (base, state) = serve_agents_in(&base_url, dir.path()).await;
    (base, dir, state)
}

async fn serve_agents_in(base_url: &str, state_dir: &Path) -> (String, AppState) {
    let (state, base) = spawn_direct_router(&chat_config(state_dir), base_url).await;
    state
        .menu()
        .set_selected("openai/test-model")
        .expect("the provider listed the selected model");
    (base, state)
}

async fn connect(base: &str) -> JsonSocket {
    connect_agents(base).await
}

/// Whether `frame` is the durable event of the agent waiting on its empty
/// inbox for the operator.
pub(crate) fn is_awaiting(frame: &serde_json::Value) -> bool {
    frame["type"] == "agent_event" && frame["event"]["kind"] == "awaiting_input"
}

/// Receives frames until the agent's next `awaiting_input` event and
/// returns it, asserting no error frame slips through on the way.
pub(crate) async fn next_wait(socket: &mut JsonSocket) -> serde_json::Value {
    socket
        .recv_until(Duration::from_secs(10), |frame| {
            assert_ne!(
                frame["type"], "error",
                "no error frame may come between: {frame}"
            );
            is_awaiting(frame)
        })
        .await
}

/// Sends the operator's message `text`.
pub(crate) async fn answer(socket: &mut JsonSocket, text: &str) {
    socket
        .send_json(&json!({ "type": "input_response", "text": text }))
        .await;
}

/// Everything one turn produced, collected until its completed reply
/// event: the delta frames, the durable event frames, and apart from
/// them the `awaiting_input` events on the way, which only a reconnect puts
/// ahead of a turn: live, the wait that leads into a turn was read before
/// its message was sent.
pub(crate) struct Turn {
    pub(crate) deltas: Vec<serde_json::Value>,
    pub(crate) events: Vec<serde_json::Value>,
    pub(crate) waits: Vec<serde_json::Value>,
}

/// Collects frames until the turn's `agent_message` event arrives,
/// splitting deltas, durable events, and waits, and refusing error
/// frames.
pub(crate) async fn collect_turn(socket: &mut JsonSocket) -> Turn {
    let mut deltas = Vec::new();
    let mut events = Vec::new();
    let mut waits = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = socket.recv_json().await;
            match frame["type"].as_str() {
                Some("agent_delta") => deltas.push(frame),
                Some("agent_event") if is_awaiting(&frame) => waits.push(frame),
                Some("agent_event") => {
                    let done = frame["event"]["kind"] == "agent_message";
                    events.push(frame);
                    if done {
                        break;
                    }
                }
                Some("error" | "session_ended") => {
                    panic!("unexpected frame during a turn: {frame}")
                }
                // Status frames interleave freely.
                _ => {}
            }
        }
    })
    .await
    .expect("the turn completes within the deadline");
    Turn {
        deltas,
        events,
        waits,
    }
}

/// Concatenates the turn's text-delta contents.
pub(crate) fn delta_text(turn: &Turn) -> String {
    turn.deltas
        .iter()
        .filter(|delta| delta["kind"] == "text")
        .filter_map(|delta| delta["content"].as_str())
        .collect()
}

mod lifecycle;
mod refusals;
mod replacement;
mod turns;
