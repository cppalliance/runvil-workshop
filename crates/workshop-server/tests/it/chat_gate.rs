//! THE CHAT GATE: in-process tests over a loopback Runvil Gateway fixture,
//! each pinned to a behavior the built-in `chat` agent must keep.
//!
//! Every test uses the same fixed chat as the panel. The gateway fixture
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
use runvil_host::client::{GatewayErrorResponse, InferWireEvent, InferWireRequest};
use runvil_types::{Error, ErrorCode, MessageRole, StreamBlockPosition, StreamDelta, StreamEvent};
use serde_json::json;

use workshop_server::{AppState, MountConfig};

use crate::agents::{answer, collect_turn, delta_text, is_awaiting, next_wait};
use crate::common::{
    JsonSocket, call_round, chat_config, connect_agents, echo_stream, gateway_sse_event, item_text,
    item_tool_call_id, launch, provider_models, provider_models_with_descriptors,
    spawn_direct_router, spawn_provider, trailing_input_text,
};

/// Every gateway inference request the gate mock received, in arrival
/// order: the gate's proof of exactly what the model was shown.
type CapturedRequests = Arc<Mutex<Vec<InferWireRequest>>>;

/// The gate mock: streams `echo:<last user message>` as a reasoning delta
/// plus split content, echoing the requested model name back on the reply.
/// Two message texts select failure shapes - `fail` is declined with a 500,
/// and `hang` opens the stream, sends one content delta, and never finishes.
/// Every request is captured for the history proofs.
fn gate_completions(captured: &CapturedRequests, body: &str) -> Response {
    let request: InferWireRequest =
        serde_json::from_str(body).expect("the request is valid InferWireRequest JSON");
    captured
        .lock()
        .expect("the capture lock is healthy")
        .push(request.clone());
    let model = request.request.model().name();
    let last = trailing_input_text(&request);
    if last == "fail" {
        let err = Error::specific(ErrorCode::ServerError, "injected model failure");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(GatewayErrorResponse::new(err)),
        )
            .into_response();
    }
    if last == "hang" {
        let opening = gateway_sse_event(&InferWireEvent::Event(StreamEvent::BlockDelta {
            at: StreamBlockPosition {
                message: 0,
                block: 0,
            },
            piece: StreamDelta::Text("nev".to_owned()),
        }));
        let stream = futures_util::stream::iter([Ok::<_, std::io::Error>(opening)])
            .chain(futures_util::stream::pending());
        return (
            [(header::CONTENT_TYPE, "text/event-stream")],
            Body::from_stream(stream),
        )
            .into_response();
    }
    echo_stream(model, &last)
}

/// One Workshop server over the gate mock.
struct GateServer {
    /// The server's `ws://` base URL.
    ws_base: String,
    /// The shared state handle: menu, catalog, and session registry.
    state: AppState,
    /// The mock's captured requests.
    captured: CapturedRequests,
    /// The gateway's response to the next discovery request.
    listing: Arc<Mutex<serde_json::Value>>,
    /// Keep the server's temporary state directory alive.
    _dir: tempfile::TempDir,
}

impl GateServer {
    /// Change the upstream list, leaving Workshop's last discovery intact.
    fn set_listing(&self, listing: serde_json::Value) {
        *self.listing.lock().expect("gateway listing") = listing;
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
        get(move || async move { axum::Json(listed.lock().expect("gateway listing").clone()) }),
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
        .expect("the selected model is in the gateway listing");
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
fn role_content_pairs(request: &InferWireRequest) -> Vec<(String, String)> {
    request
        .request
        .messages()
        .iter()
        .skip_while(|message| message.role() == MessageRole::System)
        .map(|message| (message.role().as_str().to_owned(), item_text(message)))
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
