//! Recorded microphone audio through Workshop's router and bundled chat editor.

use std::path::Path;
use std::process::Command;

use runvil_speech::test_fixtures::{ScriptedDecoder, ScriptedModelFactory, scripted_service};
use tokio::net::TcpListener;

use crate::app::{router, test_helpers::state_for};

#[tokio::test]
async fn recorded_speech_revises_the_editor_then_undoes_and_sends() {
    let (state, dir) = state_for();
    let runtime = state
        .registry()
        .state::<super::Runtime>()
        .expect("speech registered");
    let interim = ScriptedDecoder::new();
    interim.push_text("And sew my");
    interim.push_text("And so I follow");
    interim.push_text("And so my fellow Americans");
    let final_pass = ScriptedDecoder::new();
    final_pass.push_text("And so, my fellow Americans.");
    let factory = ScriptedModelFactory::new(interim.clone()).with_final(final_pass.clone());
    let speech = scripted_service(factory, 15, 25).expect("scripted workers start");
    assert!(runtime.speech.set(speech.clone()).is_ok());

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("bound address");
    let server = tokio::spawn(async move { axum::serve(listener, router(state)).await });
    let bundle_copy = dir.path().join("ui");
    let status = tokio::task::spawn_blocking(move || {
        Command::new("node")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui/app/test/speech-editor.js"))
            .arg(format!("http://{address}"))
            .arg(Path::new(env!("OUT_DIR")).join("ui-dist"))
            .arg(bundle_copy)
            .status()
    })
    .await
    .expect("join editor test")
    .expect("run Node.js");
    server.abort();
    speech.shutdown().await.expect("stop speech workers");
    assert!(status.success(), "speech editor test exited with {status}");

    // Three half-second appends at 24 kHz reach Core as growing 16 kHz windows.
    let windows = interim.requests();
    assert_eq!(windows.len(), 3);
    let finals = final_pass.requests();
    assert_eq!(finals.len(), 1);
    assert_eq!(finals[0].samples().len(), 24_000);
    for (index, window) in windows.iter().enumerate() {
        assert_eq!(window.samples().len(), (index + 1) * 8_000);
        assert!(finals[0].samples().starts_with(window.samples()));
    }
}
