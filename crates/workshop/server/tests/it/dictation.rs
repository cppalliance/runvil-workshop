//! Local dictation through the Workshop router.

use std::process::Command;

use axum::http::StatusCode;
use tokio_tungstenite::tungstenite::Error as SocketError;

use crate::common::{TestServer, spawn_router, test_config};

#[tokio::test]
async fn unavailable_dictation_returns_503_without_contacting_a_gateway() {
    let dir = tempfile::tempdir().expect("state");
    let config = test_config("http://127.0.0.1:1", dir.path());
    // This router does not run background tasks, so speech stays unloaded.
    let (_state, base) = spawn_router(&config).await;
    let error = tokio_tungstenite::connect_async(format!("{base}/v1/realtime"))
        .await
        .expect_err("no model has loaded");
    let SocketError::Http(response) = error else {
        panic!("expected HTTP refusal, got {error}");
    };
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[test]
#[ignore = "requires cached speech assets, FFmpeg and RUNVIL_WHISPER_AUDIO pointing to jfk.wav"]
fn the_ui_transcribes_a_recording_with_the_gateway_offline() {
    let server = TestServer::spawn("http://127.0.0.1:1");
    let result = Command::new("node")
        .arg("tests/dictation.mjs")
        .arg(server.http_url("/"))
        .status()
        .expect("start the Workshop client");
    assert!(result.success(), "{result}");
}
