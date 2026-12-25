//! THE CHAT GATE: in-process tests over a loopback OpenAI provider, each
//! pinned to a behavior the built-in `chat` agent must keep.
//!
//! Every test uses the same fixed chat as the panel. The provider
//! captures requests so the tests can check the actual model history.

// clippy.toml's allow-expect-in-tests covers #[test] functions only, not
// the helpers they share; failing a test by panicking with the invariant
// named is exactly what these are for.
#![expect(
    clippy::expect_used,
    reason = "test helpers fail by panicking with the invariant named"
)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::StreamExt as _;
use serde_json::json;

use workshop_server::{AppState, MountConfig};

use crate::agents::{answer, collect_turn, delta_text, is_awaiting, next_wait};
use crate::common::{
    JsonSocket, call_round, chat_config, connect_agents, echo_stream, launch, provider_models,
    spawn_direct_router, spawn_provider, sse_chunk, sse_line,
};

/// Every completion request body the gate mock received, in arrival
/// order: the gate's proof of exactly what the model was shown.
type CapturedRequests = Arc<Mutex<Vec<serde_json::Value>>>;

/// The gate mock: streams `echo:<last user message>` as a reasoning chunk
/// plus split content, echoing the requested model id back on every
/// chunk. Two message texts select failure shapes - `fail` is declined
/// with a 500, and `hang` opens the stream, sends one content chunk, and
/// never finishes. Every request body is captured for the history proofs.
fn gate_completions(captured: &CapturedRequests, body: &str) -> Response {
    let request: serde_json::Value = serde_json::from_str(body).expect("the request is JSON");
    captured
        .lock()
        .expect("the capture lock is healthy")
        .push(request.clone());
    let model = request["model"]
        .as_str()
        .expect("the provider gets a model name");
    let last = request["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .and_then(|message| message["content"].as_str())
        .expect("the request includes a user message");
    if last == "fail" {
        let refusal = json!({"error":{"message":"injected model failure","type":"server_error"}});
        return (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(refusal)).into_response();
    }
    let null = serde_json::Value::Null;
    if last == "hang" {
        let opening = sse_line(&sse_chunk(model, &json!({ "role": "assistant" }), &null))
            + &sse_line(&sse_chunk(model, &json!({ "content": "nev" }), &null));
        let stream = futures_util::stream::iter([Ok::<_, std::io::Error>(opening)])
            .chain(futures_util::stream::pending());
        return (
            [(header::CONTENT_TYPE, "text/event-stream")],
            Body::from_stream(stream),
        )
            .into_response();
    }
    echo_stream(model, last)
}

/// One Workshop server over the gate mock.
struct GateServer {
    /// The server's `ws://` base URL.
    ws_base: String,
    /// The shared state handle: menu, catalog, and session registry.
    state: AppState,
    /// The mock's captured request bodies.
    captured: CapturedRequests,
    /// The provider's response to the next discovery request.
    listing: Arc<Mutex<serde_json::Value>>,
    /// Keep the server's temporary state directory alive.
    _dir: tempfile::TempDir,
}

impl GateServer {
    /// Change the upstream list, leaving Workshop's last discovery intact.
    fn set_listing(&self, listing: serde_json::Value) {
        *self.listing.lock().expect("provider listing") = listing;
    }

    /// Explicit discovery through Workshop's HTTP endpoint.
    async fn refresh(&self, expected: StatusCode) -> serde_json::Value {
        let base = self.ws_base.replacen("ws://", "http://", 1);
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("loopback client")
            .get(format!("{base}/v1/models"))
            .send()
            .await
            .expect("Workshop answers the model refresh");
        assert_eq!(response.status(), expected);
        response.json().await.expect("Workshop returns JSON")
    }
}

async fn spawn_chat_server(models: &[&str]) -> GateServer {
    spawn_gate(models, Vec::new(), gate_completions).await
}

/// Select the first upstream model through its discovered chat route.
async fn spawn_gate(
    models: &[&str],
    mounts: Vec<MountConfig>,
    complete: impl Fn(&CapturedRequests, &str) -> Response + Clone + Send + Sync + 'static,
) -> GateServer {
    let captured = CapturedRequests::default();
    let mock = Arc::clone(&captured);
    let listing = Arc::new(Mutex::new(provider_models(models)));
    let listed = Arc::clone(&listing);
    let provider = spawn_provider(
        get(move || async move { axum::Json(listed.lock().expect("provider listing").clone()) }),
        post(move |body: String| async move { complete(&mock, &body) }),
    )
    .await;
    let dir = tempfile::TempDir::new().expect("tempdir");
    let mut config = chat_config(dir.path());
    config.agents.mounts = mounts;
    let (state, ws_base) = spawn_direct_router(&config, &provider).await;
    state
        .menu()
        .set_selected(&format!("openai/{}", models[0]))
        .expect("the selected model is in the provider listing");
    GateServer {
        ws_base,
        state,
        captured,
        listing,
        _dir: dir,
    }
}

async fn connect_chat(base: &str) -> JsonSocket {
    connect_agents(base).await
}

async fn launch_chat(socket: &mut JsonSocket) -> String {
    launch(socket).await
}

/// The `(role, content)` pairs of one captured request's message list,
/// without its leading system messages: these gates pin the conversation,
/// so they read the same whether or not the chat agent opens with a
/// system message.
fn role_content_pairs(request: &serde_json::Value) -> Vec<(String, String)> {
    request["messages"]
        .as_array()
        .expect("a captured request includes a messages array")
        .iter()
        .skip_while(|message| message["role"] == "system")
        .map(|message| {
            (
                message["role"]
                    .as_str()
                    .expect("every message has a role")
                    .to_owned(),
                message["content"]
                    .as_str()
                    .expect("every message has string content")
                    .to_owned(),
            )
        })
        .collect()
}

/// Builds one owned `(role, content)` pair for the assertions.
fn pair(role: &str, content: &str) -> (String, String) {
    (role.to_owned(), content.to_owned())
}

mod canonical_sequence;
mod compaction;
mod files;
mod lifecycle;
mod overload;
mod protocol;
mod recovery;
