//! Workshop chat against the real Gateway named by the environment.
//!
//! Every test here is ignored unless asked for, because it needs a running
//! Gateway that serves a chat model:
//!
//! ```text
//! RUNVIL_E2E_GATEWAY=http://127.0.0.1:8189/v1 RUNVIL_E2E_KEY=<key> \
//!     cargo nextest run -p workshop-server -E 'test(live::)' --run-ignored ignored-only -j 1
//! ```
//!
//! `RUNVIL_E2E_GATEWAY` is the Gateway's API root and `RUNVIL_E2E_KEY` is
//! its key. The tests share that one Gateway, so `-j 1` runs them one at
//! a time.
//!
//! The chat model the tests are run on is CheapSeek
//! (<https://github.com/cppalliance/cheapseek>), a test server that
//! answers by rule, with no inference. The Gateway reaches it as a remote
//! endpoint. Each test asserts what any sensible reply satisfies and
//! nothing about its wording. The model must offer a context of at least
//! 32768 tokens, which the built-in chat agent requires, and one test
//! needs the Gateway's `trust_loopback` off.

// clippy.toml's allow-expect-in-tests covers #[test] functions only, not
// the helpers they share; failing a test by panicking with the invariant
// named is exactly what these are for.
#![expect(
    clippy::expect_used,
    reason = "test helpers fail by panicking with the invariant named"
)]

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use workshop_server::{AgentsConfig, AppState, Config, GatewayConfig, MountConfig, ServerConfig};

use crate::common::{JsonSocket, launch, plugin_dir, spawn_router};

/// How long one step of a real run may take. CheapSeek answers in
/// milliseconds; the margin covers a Gateway that is still starting.
pub(crate) const STEP: Duration = Duration::from_secs(120);

/// The Gateway the environment names: its base URL with no path, and its
/// key.
pub(crate) fn gateway() -> (String, String) {
    let root = std::env::var("RUNVIL_E2E_GATEWAY").expect("RUNVIL_E2E_GATEWAY is the API root");
    let key = std::env::var("RUNVIL_E2E_KEY").expect("RUNVIL_E2E_KEY is the Gateway's key");
    let base = root.trim_end_matches('/').trim_end_matches("/v1");
    (base.to_owned(), key)
}

/// A Workshop server backed by `state_dir` and the live model catalog.
async fn live_server_in(state_dir: &Path, mounts: Vec<MountConfig>) -> (String, AppState) {
    let (base_url, api_key) = gateway();
    let config = Config {
        gateway: GatewayConfig {
            base_url: base_url.clone(),
            api_key: api_key.clone(),
        },
        server: ServerConfig {
            state_dir: state_dir.to_path_buf(),
            ..ServerConfig::default()
        },
        agents: AgentsConfig {
            plugins: Some(plugin_dir()),
            mounts,
            ..AgentsConfig::default()
        },
    };
    let (state, base) = spawn_router(&config).await;
    // The router is bound without the serving loop, which is what fetches
    // the catalog in the product, so the test fetches it the same way.
    let listed: Value = reqwest::Client::new()
        .get(format!("{base_url}/v1/models"))
        .bearer_auth(&api_key)
        .send()
        .await
        .expect("the Gateway answers its model list")
        .json()
        .await
        .expect("the model list is JSON");
    let models = listed["data"]
        .as_array()
        .expect("the model list holds a `data` array")
        .clone();
    assert!(!models.is_empty(), "the Gateway serves at least one model");
    state.catalog().publish(models);
    (base, state)
}

/// Boot a server with a fresh state directory.
pub(crate) async fn live_server() -> (String, tempfile::TempDir, AppState) {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let (base, state) = live_server_in(dir.path(), Vec::new()).await;
    (base, dir, state)
}

/// Open the built-in chat.
pub(crate) async fn launched(base: &str) -> JsonSocket {
    let mut socket = JsonSocket::connect(&format!("{base}/agents/ws")).await;
    assert_eq!(
        socket.recv_json().await["type"],
        "agents",
        "the connect-time push lists conversations"
    );
    launch(&mut socket).await;
    socket
}

/// Receives frames until the event of kind `kind`, refusing an error
/// frame on the way, and returns that event's frame.
pub(crate) async fn event_of(socket: &mut JsonSocket, kind: &str) -> Value {
    socket
        .recv_until(STEP, |frame| {
            assert_ne!(
                frame["type"], "error",
                "no error frame may come before `{kind}`: {frame}"
            );
            frame["type"] == "agent_event" && frame["event"]["kind"] == kind
        })
        .await
}

/// Sends the operator's message `text`.
pub(crate) async fn say(socket: &mut JsonSocket, text: &str) {
    socket
        .send_json(&json!({ "type": "input_response", "text": text }))
        .await;
}

#[tokio::test]
#[ignore = "needs a running Gateway with a chat model; set RUNVIL_E2E_GATEWAY and RUNVIL_E2E_KEY"]
async fn a_chat_message_gets_a_text_reply() {
    let (base, _dir, _state) = live_server().await;
    let mut socket = launched(&base).await;
    event_of(&mut socket, "awaiting_input").await;
    say(&mut socket, "Say hello.").await;
    let reply = event_of(&mut socket, "agent_message").await;
    assert!(
        reply["event"]["content"]
            .as_str()
            .is_some_and(|text| !text.trim().is_empty()),
        "the model's reply reaches the client as text: {reply}"
    );
    event_of(&mut socket, "awaiting_input").await;
    socket.close().await;
}

#[tokio::test]
#[ignore = "needs a running Gateway with a chat model; set RUNVIL_E2E_GATEWAY and RUNVIL_E2E_KEY"]
async fn the_chat_agent_recalls_a_name_from_an_earlier_message() {
    let (base, _dir, _state) = live_server().await;
    let mut socket = launched(&base).await;

    event_of(&mut socket, "awaiting_input").await;
    say(&mut socket, "Hi, I'm Sam.").await;
    event_of(&mut socket, "agent_message").await;
    event_of(&mut socket, "awaiting_input").await;
    say(&mut socket, "What is my name?").await;
    let second = event_of(&mut socket, "agent_message").await;
    let text = second["event"]["content"].as_str().unwrap_or_default();
    assert!(
        text.contains("Sam"),
        "the second reply holds the name from the first message: {second}"
    );
    socket.close().await;
}

#[tokio::test]
#[ignore = "needs a running Gateway with a chat model; set RUNVIL_E2E_GATEWAY and RUNVIL_E2E_KEY"]
async fn a_model_calls_a_chat_tool_then_replies() {
    let (base, _dir, _state) = live_server().await;
    let mut socket = launched(&base).await;
    event_of(&mut socket, "awaiting_input").await;
    say(
        &mut socket,
        "Call ListDir on / and tell me what it returned.",
    )
    .await;
    event_of(&mut socket, "tool_call").await;
    event_of(&mut socket, "tool_call_update").await;
    let reply = event_of(&mut socket, "agent_message").await;
    assert!(
        reply["event"]["content"]
            .as_str()
            .is_some_and(|text| !text.trim().is_empty())
    );
    socket.close().await;
}

#[tokio::test]
#[ignore = "needs a running Gateway with a chat model and `trust_loopback = false`; set RUNVIL_E2E_GATEWAY and RUNVIL_E2E_KEY"]
async fn a_keyless_request_is_refused_and_workshops_run_still_ends_with_text() {
    let (base_url, _key) = gateway();
    let keyless = reqwest::Client::new()
        .post(format!("{base_url}/v1/chat/completions"))
        .json(&json!({
            "model": "any",
            "messages": [{ "role": "user", "content": "ping" }],
        }))
        .send()
        .await
        .expect("the Gateway answers the keyless request");
    assert_eq!(
        keyless.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "a request with no key is refused; this test needs a Gateway whose `trust_loopback` is false"
    );

    let (base, _dir, _state) = live_server().await;
    let mut socket = launched(&base).await;
    event_of(&mut socket, "awaiting_input").await;
    say(&mut socket, "Say hello.").await;
    let reply = event_of(&mut socket, "agent_message").await;
    assert!(
        reply["event"]["content"]
            .as_str()
            .is_some_and(|text| !text.trim().is_empty()),
        "Workshop sends its key, so its run still ends with text: {reply}"
    );
    event_of(&mut socket, "awaiting_input").await;
    socket.close().await;
}

#[tokio::test]
#[ignore = "needs a running Gateway with a chat model; set RUNVIL_E2E_GATEWAY and RUNVIL_E2E_KEY"]
async fn a_configured_mount_is_readable_read_only_during_a_live_run() {
    let mounted = tempfile::TempDir::new().expect("tempdir for mount");
    let host_file = mounted.path().join("greeting.txt");
    std::fs::write(&host_file, "hello-from-mount").expect("the mounted host file writes");
    let state_dir = tempfile::TempDir::new().expect("tempdir for server state");
    let (base, _state) = live_server_in(
        state_dir.path(),
        vec![MountConfig {
            source: mounted.path().to_path_buf(),
            at: "/mnt/host".to_owned(),
        }],
    )
    .await;
    let mut socket = launched(&base).await;
    event_of(&mut socket, "awaiting_input").await;
    say(
        &mut socket,
        "Use Read on /mnt/host/greeting.txt and tell me its contents.",
    )
    .await;
    let read = event_of(&mut socket, "tool_call_update").await;
    assert!(
        read["event"]["content"]
            .as_str()
            .is_some_and(|text| text.contains("hello-from-mount"))
    );
    event_of(&mut socket, "agent_message").await;
    assert_eq!(
        std::fs::read_to_string(&host_file).expect("the mounted host file still reads"),
        "hello-from-mount",
        "the mounted host directory stays untouched"
    );
    socket.close().await;
}

#[tokio::test]
#[ignore = "needs a running Gateway with a chat model; set RUNVIL_E2E_GATEWAY and RUNVIL_E2E_KEY"]
async fn a_reattached_chat_recalls_the_first_turn_and_discards() {
    let state_dir = tempfile::TempDir::new().expect("tempdir for server state");
    let (base, state) = live_server_in(state_dir.path(), Vec::new()).await;
    let mut socket = JsonSocket::connect(&format!("{base}/agents/ws")).await;
    assert_eq!(
        socket.recv_json().await["type"],
        "agents",
        "the connect-time push lists conversations"
    );
    let session = launch(&mut socket).await;

    event_of(&mut socket, "awaiting_input").await;
    say(&mut socket, "Hi, I'm Sam.").await;
    event_of(&mut socket, "agent_message").await;
    event_of(&mut socket, "awaiting_input").await;

    socket.send_json(&json!({ "type": "close" })).await;
    socket.close().await;
    assert!(state.agents().active(&session).is_some());

    let mut socket = JsonSocket::connect(&format!("{base}/agents/ws")).await;
    let connect = socket.recv_json().await;
    assert_eq!(
        (&connect["type"], &connect["resumable"]),
        (
            &json!("agents"),
            &json!([{ "session": session, "agent": "chat", "title": "Hi, I'm Sam." }])
        ),
        "the running server lists the detached chat: {connect}"
    );
    socket
        .send_json(&json!({ "type": "resume", "session": session }))
        .await;
    let acknowledged = socket
        .recv_until(STEP, |frame| {
            frame["type"] == "agent_session" || frame["type"] == "error"
        })
        .await;
    assert_eq!(acknowledged["type"], "agent_session", "{acknowledged}");

    let previous_user = event_of(&mut socket, "user_message").await;
    assert_eq!(previous_user["event"]["content"], "Hi, I'm Sam.");
    event_of(&mut socket, "agent_message").await;
    event_of(&mut socket, "awaiting_input").await;

    say(&mut socket, "What is my name?").await;
    let second = event_of(&mut socket, "agent_message").await;
    let text = second["event"]["content"].as_str().unwrap_or_default();
    assert!(
        text.contains("Sam"),
        "the reattached chat recalls the name from before the disconnect: {second}"
    );
    event_of(&mut socket, "awaiting_input").await;

    socket.send_json(&json!({ "type": "close" })).await;
    socket
        .send_json(&json!({ "type": "discard", "session": session }))
        .await;
    let discarded = socket
        .recv_until(STEP, |frame| frame["type"] != "agents")
        .await;
    assert_eq!(
        discarded,
        json!({ "type": "discarded", "session": session }),
        "discard removes the detached conversation"
    );
    let mut check = JsonSocket::connect(&format!("{base}/agents/ws")).await;
    assert_eq!(
        check.recv_json().await["resumable"],
        json!([]),
        "the discarded conversation no longer appears in history"
    );
    check.close().await;
    socket.close().await;
}
