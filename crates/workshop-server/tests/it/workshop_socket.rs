//! Characterization tests for the `/ws` workshop socket: the boot
//! snapshots (status, catalog, workbench), the unsolicited status frames
//! sent on the socket, and the Model-menu events, pinned end to end.
//!
//! Each session uses real discovery against a loopback model listing.

// clippy.toml's allow-expect-in-tests covers #[test] functions only, not
// the helpers they share; failing a test by panicking with the invariant
// named is exactly what these are for.
#![expect(
    clippy::expect_used,
    reason = "test helpers fail by panicking with the invariant named"
)]

mod menu;
mod status;

use axum::http::StatusCode;
use axum::routing::{MethodRouter, get, post};
use serde_json::{Value, json};
use workshop_server::AppState;

use crate::common::{
    JsonSocket, RECV_TIMEOUT, provider_models, spawn_direct_router, spawn_provider, test_config,
};

async fn spawn_session_server(models: MethodRouter) -> (String, tempfile::TempDir, AppState) {
    let provider = spawn_provider(models, post(|| async { StatusCode::NOT_IMPLEMENTED })).await;
    let state_dir = tempfile::TempDir::new().expect("tempdir");
    let (state, base) = spawn_direct_router(&test_config(state_dir.path()), &provider).await;
    (format!("{base}/ws"), state_dir, state)
}

fn two_models() -> MethodRouter {
    get(|| async { axum::Json(provider_models(&["alpha", "team/beta"])) })
}

/// The workbench follows the status and catalog snapshots on connection.
async fn ready_socket(url: &str) -> JsonSocket {
    let mut socket = JsonSocket::connect(url).await;
    assert_eq!(socket.recv_json().await["type"], "status");
    assert_eq!(socket.recv_json().await["type"], "models");
    let menu = socket.recv_json().await;
    assert_eq!(menu["type"], "workbench");
    assert_eq!(menu["chat_ready"], true);
    socket
}

async fn next_frame(socket: &mut JsonSocket, kind: &str) -> Value {
    socket
        .recv_until(RECV_TIMEOUT, |frame| frame["type"] == kind)
        .await
}
