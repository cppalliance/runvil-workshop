//! The menu's model selection and recovery after a provider refresh.

use super::*;

/// GATE 3 - model switch. The dropdown's pick is read at each round, so
/// a model picked between turns serves the live run's next round, and
/// the transcript keeps each round's own model across a reattach.
#[tokio::test]
async fn gate_a_model_picked_between_turns_serves_the_next_round() {
    let server = spawn_chat_server(&["model-a", "model-b"]).await;
    let mut socket = connect_chat(&server.ws_base).await;
    let session = launch_chat(&mut socket).await;

    next_wait(&mut socket).await;
    answer(&mut socket, "one").await;
    let turn = collect_turn(&mut socket).await;
    let reply = turn.events.last().expect("the first turn completes");
    assert_eq!(
        reply["event"]["model"], "model-a",
        "the first turn runs on the selected model"
    );

    let mut picker = JsonSocket::connect(&format!("{}/ws", server.ws_base)).await;
    picker
        .send_json(&json!({"type":"select_model","model":"openai/model-b"}))
        .await;
    picker
        .recv_until(Duration::from_secs(10), |frame| {
            assert_ne!(frame["type"], "error", "{frame}");
            frame["type"] == "workbench" && frame["selected"] == "openai/model-b"
        })
        .await;

    next_wait(&mut socket).await;
    answer(&mut socket, "two").await;
    let turn = collect_turn(&mut socket).await;
    let reply = turn.events.last().expect("the second turn completes");
    assert_eq!(
        reply["event"]["model"], "model-b",
        "the next round's reply names the model picked between turns"
    );
    {
        let requests = server.captured.lock().expect("the capture lock is healthy");
        assert_eq!(requests[0].request.model().name(), "model-a");
        assert_eq!(
            requests[1].request.model().name(),
            "model-b",
            "the next round is sent to the new pick"
        );
    }

    next_wait(&mut socket).await;
    socket.send_json(&json!({"type":"close"})).await;
    socket
        .send_json(&json!({"type":"resume","session":session}))
        .await;
    let ack = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] != "agents")
        .await;
    assert_eq!(ack["session"], session);
    for model in ["model-a", "model-b"] {
        let history = collect_turn(&mut socket).await;
        assert_eq!(history.deltas, [] as [serde_json::Value; 0]);
        assert_eq!(
            history.events.last().expect("previous reply")["event"]["model"],
            model
        );
    }
    next_wait(&mut socket).await;
    assert_eq!(
        server.captured.lock().expect("request lock").len(),
        2,
        "reattachment sends no completion"
    );
    picker.close().await;
    socket.close().await;
}

/// A transcription-only refresh clears both chat pickers. Launching still
/// opens the transcript, and a later refresh makes that same chat usable.
#[tokio::test]
async fn gate_a_refresh_restores_chat_after_a_speech_only_listing() {
    let server = spawn_chat_server(&["initial"]).await;
    let mut workbench = JsonSocket::connect(&format!("{}/ws", server.ws_base)).await;
    let initial = workbench
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "models")
        .await;
    assert_eq!(initial["models"][0]["id"], "openai/initial");
    let speech = runvil_types::ModelDescriptor::new(
        runvil_types::ModelId::new("openai", "whisper-base-en").expect("valid id"),
        "Speech",
        None,
        None,
    )
    .with_kind(runvil_types::ModelWorkload::Transcription)
    .with_provider("openai");
    server.set_listing(provider_models_with_descriptors(vec![speech.clone()]));
    let error = server.refresh(StatusCode::SERVICE_UNAVAILABLE).await;
    assert_eq!(error["error"]["code"], "models_unavailable");
    let speech_only = workbench
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "models")
        .await;
    assert_eq!(speech_only["models"], json!([]));
    assert!(!server.state.menu().latest().expect("menu").chat_ready);
    assert!(
        server
            .state
            .menu()
            .set_selected("openai/whisper-base-en")
            .is_err()
    );

    let mut socket = connect_chat(&server.ws_base).await;
    let session = launch_chat(&mut socket).await;
    next_wait(&mut socket).await;
    let chat = server.state.agents().active(&session).expect("ready chat");
    assert!(server.captured.lock().expect("captures").is_empty());
    let chat_a = runvil_types::ModelDescriptor::new(
        runvil_types::ModelId::new("openai", "team/model").expect("valid id"),
        "Chat",
        None,
        None,
    )
    .with_kind(runvil_types::ModelWorkload::Chat)
    .with_provider("openai");
    let chat_b = runvil_types::ModelDescriptor::new(
        runvil_types::ModelId::new("openai-responses", "team/model").expect("valid id"),
        "Chat",
        None,
        None,
    )
    .with_kind(runvil_types::ModelWorkload::Chat)
    .with_provider("openai");
    server.set_listing(provider_models_with_descriptors(vec![
        speech, chat_a, chat_b,
    ]));
    workbench
        .send_json(&json!({"type":"refresh_models","id":7}))
        .await;
    let chat_only = workbench
        .recv_until(Duration::from_secs(10), |frame| {
            assert_ne!(frame["type"], "error", "{frame}");
            frame["type"] == "models"
        })
        .await;
    let models = chat_only["models"].as_array().expect("picker models");
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["id"], "openai/team/model");
    assert_eq!(models[1]["id"], "openai-responses/team/model");
    assert!(models.iter().all(|model| model["kind"] == "chat"));
    let menu = server.state.menu().latest().expect("menu");
    assert!(menu.chat_ready);
    assert_eq!(menu.selected_model.as_deref(), Some("openai/team/model"));
    answer(&mut socket, "after startup").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(delta_text(&turn), "echo:after startup");
    assert_eq!(server.state.agents().active(&session), Some(chat));
    {
        let requests = server.captured.lock().expect("the capture lock is healthy");
        assert_eq!(requests.len(), 1, "exactly one completion was dispatched");
        assert_eq!(requests[0].request.model().name(), "team/model");
    }
    workbench.close().await;
    socket.close().await;
}
