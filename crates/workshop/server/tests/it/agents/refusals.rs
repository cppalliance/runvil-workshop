//! Protocol refusals over `/agents/ws`: every malformed or out-of-turn
//! frame is an error frame, the socket survives its refusals, a message
//! before the run starts is refused, a missing login is reported on input,
//! and a resume must name a conversation in this server.

use super::*;

#[tokio::test]
async fn a_resume_of_an_unknown_id_is_refused_and_opens_no_file() {
    let (base, dir, _state) = spawn_agent_server().await;
    let mut socket = connect(&base).await;
    let unminted = "0".repeat(32);
    for id in [
        "../escaped",
        "ABCDEF0123456789ABCDEF0123456789",
        unminted.as_str(),
    ] {
        socket
            .send_json(&json!({ "type": "resume", "session": id }))
            .await;
        let refusal = socket
            .recv_until(Duration::from_secs(10), |frame| frame["type"] == "error")
            .await;
        assert_eq!(
            refusal["message"], "no unfinished conversation has this id",
            "{id:?}"
        );
    }
    assert!(
        !dir.path().join("harness").exists(),
        "a refused resume leaves the state directory alone"
    );
    socket.close().await;
}

#[tokio::test]
async fn missing_login_reports_the_same_recovery_steps_on_refresh_and_input() {
    // The fixture build's default loader returns empty credentials. An
    // explicit loopback URL would itself configure a keyless provider.
    let dir = tempfile::TempDir::new().expect("tempdir");
    let (state, base) = crate::common::spawn_router(&chat_config(dir.path())).await;
    let mut picker = JsonSocket::connect(&format!("{base}/ws")).await;
    picker
        .send_json(&json!({"type":"refresh_models","id":42}))
        .await;
    let error = picker
        .recv_until(Duration::from_secs(10), |frame| frame["id"] == 42)
        .await;
    assert_eq!(error["type"], "error");
    let message = error["message"].as_str().expect("login diagnostic");
    assert!(message.contains("runvil login") && message.contains("Refresh models"));
    assert!(!state.menu().latest().expect("menu").chat_ready);
    let mut socket = connect(&base).await;
    let session = launch(&mut socket).await;
    next_wait(&mut socket).await;
    answer(&mut socket, "hello").await;
    let frame = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "error")
        .await;
    assert_eq!(frame["message"], message);
    next_wait(&mut socket).await;
    assert!(state.agents().active(&session).is_some());
    picker.close().await;
    socket.close().await;
}

#[test]
fn a_message_before_the_run_starts_is_refused_with_an_error_frame() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .expect("test runtime")
        .block_on(input_during_setup());
}

async fn input_during_setup() {
    let (base, _dir, state) = spawn_agent_server().await;
    let mut socket = connect(&base).await;
    // Keep the single blocking worker occupied while the driver queues
    // Plugin setup. This pins the pre-ready interval without a timing race.
    let (release, held) = std::sync::mpsc::channel();
    let worker = tokio::task::spawn_blocking(move || held.recv_timeout(Duration::from_secs(10)));
    let session = launch(&mut socket).await;
    assert_eq!(state.agents().active(&session), None);

    answer(&mut socket, "too early").await;
    let refusal = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "error")
        .await;
    assert_eq!(
        refusal["message"], "The agent is not taking messages yet, so your message was not sent.",
        "a message before the run starts is refused out loud: {refusal}"
    );
    release.send(()).expect("release setup");
    worker.await.expect("worker joins").expect("released");
    next_wait(&mut socket).await;
    answer(&mut socket, "ready").await;
    assert_eq!(delta_text(&collect_turn(&mut socket).await), "echo:ready");
    socket.close().await;
}

#[tokio::test]
async fn refusals_are_error_frames_and_the_socket_survives() {
    let (base, _dir, _state) = spawn_agent_server().await;
    let mut socket = connect(&base).await;

    socket
        .send_json(&json!({ "type": "launch", "agent": "ghost" }))
        .await;
    let frame = socket.recv_json().await;
    assert_eq!(frame["type"], "error");
    assert!(
        frame["message"]
            .as_str()
            .is_some_and(|message| message.contains("unknown agent")),
        "an unknown agent is refused by name: {frame}"
    );

    socket
        .send_json(&json!({ "type": "attach", "session": "not-a-session" }))
        .await;
    assert_eq!(socket.recv_json().await["type"], "error");

    socket.send_json(&json!({ "type": "cancel" })).await;
    assert_eq!(
        socket.recv_json().await["type"],
        "error",
        "a cancel before any session is attached is refused"
    );

    socket.send_text("{ not json").await;
    let frame = socket.recv_json().await;
    assert_eq!(frame["type"], "error");
    assert!(
        frame["message"]
            .as_str()
            .is_some_and(|message| message.contains("invalid JSON")),
        "a malformed frame is refused, not fatal: {frame}"
    );

    socket.send_json(&json!({ "type": "mystery" })).await;
    let frame = socket.recv_json().await;
    assert_eq!(frame["type"], "error");
    assert!(
        frame["message"]
            .as_str()
            .is_some_and(|message| message.contains("unknown frame type")),
        "an unknown type is refused naming the expected ones: {frame}"
    );

    socket
        .send_json(&json!({ "type": "input_response", "text": "hi" }))
        .await;
    let frame = socket.recv_json().await;
    assert_eq!(frame["type"], "error");
    assert!(
        frame["message"]
            .as_str()
            .is_some_and(|message| message.contains("before a session is attached")),
        "an input_response before any session is attached is refused: {frame}"
    );

    // The socket survives its refusals: a real launch still works, and a
    // second launch on the same socket is refused - agent windows are
    // modal, one session per socket.
    let _session = launch(&mut socket).await;
    socket
        .send_json(&json!({ "type": "launch", "agent": "chat" }))
        .await;
    let frame = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "error")
        .await;
    assert!(
        frame["message"]
            .as_str()
            .is_some_and(|message| message.contains("modal")),
        "a second launch on an attached socket is refused: {frame}"
    );

    // Attached, an input_response still validates its shape.
    socket
        .send_json(&json!({ "type": "input_response", "text": 7 }))
        .await;
    let frame = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "error")
        .await;
    assert!(
        frame["message"]
            .as_str()
            .is_some_and(|message| message.contains("invalid input_response")),
        "a shapeless input_response is refused, not fatal: {frame}"
    );

    socket.send_json(&json!({ "type": "discard" })).await;
    let frame = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "error")
        .await;
    assert_eq!(frame["message"], "discard frame without a session id");
    socket.close().await;
}
