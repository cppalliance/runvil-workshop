//! Session lifecycle over `/agents/ws`: session isolation, status-bus
//! ordering, tab close, attachment, discard, failures and process exit.

use super::*;

#[tokio::test]
async fn two_sessions_do_not_cross_talk() {
    let (base, _dir, _state) = spawn_agent_server().await;
    let mut first = connect(&base).await;
    let mut second = connect(&base).await;
    let first_id = launch(&mut first).await;
    let second_id = launch(&mut second).await;
    assert_ne!(first_id, second_id, "every launch is its own session");

    next_wait(&mut first).await;
    next_wait(&mut second).await;
    answer(&mut first, "alpha").await;
    answer(&mut second, "beta").await;
    let first_turn = collect_turn(&mut first).await;
    let second_turn = collect_turn(&mut second).await;

    assert_eq!(delta_text(&first_turn), "echo:alpha");
    assert_eq!(delta_text(&second_turn), "echo:beta");
    for turn in [&first_turn, &second_turn] {
        let indices: Vec<u64> = turn
            .events
            .iter()
            .filter_map(|event| event["index"].as_u64())
            .collect();
        assert_eq!(
            indices,
            [1, 2, 3],
            "each session's log is its own: after its own wait at 0, no foreign entries \
             shift the indices"
        );
    }
    assert_eq!(
        first_turn.events[0]["event"]["content"], "alpha",
        "the first session's history holds only its own input"
    );
    assert_eq!(
        second_turn.events[0]["event"]["content"], "beta",
        "the second session's history holds only its own input"
    );
    first.close().await;
    second.close().await;
}

#[tokio::test]
async fn status_frames_fire_in_order_and_a_completed_reply_resets_the_backoff() {
    let (base, _dir, state) = spawn_agent_server().await;
    // The backoff stands escalated, as after an outage; the completed
    // reply is the useful work that returns it to base.
    let _ = state.backoff().next_delay();
    let _ = state.backoff().next_delay();
    assert!(state.backoff().is_escalated_for_test());

    // Status updates arrive on the main `/ws` socket as unsolicited frames.
    let mut status = JsonSocket::connect(&format!("{base}/ws")).await;
    let mut socket = connect(&base).await;
    let _session = launch(&mut socket).await;
    next_wait(&mut socket).await;
    answer(&mut socket, "ping").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(delta_text(&turn), "echo:ping");

    // Thinking on turn dispatch, Generating on the first answer delta,
    // idle at the agent's next wait on its inbox - scanned in order
    // through the status stream.
    let deadline = Duration::from_secs(10);
    let thinking = status
        .recv_until(deadline, |frame| {
            frame["type"] == "status" && frame["activity"] == "thinking"
        })
        .await;
    assert_eq!(thinking["label"], "Running agent turn");
    let generating = status
        .recv_until(deadline, |frame| {
            frame["type"] == "status" && frame["activity"] == "generating"
        })
        .await;
    assert_eq!(generating["label"], "Streaming response...");
    let idle = status
        .recv_until(deadline, |frame| {
            frame["type"] == "status" && frame["label"] == "Ready"
        })
        .await;
    assert_eq!(idle["activity"], "general");
    assert!(
        !state.backoff().is_escalated_for_test(),
        "a completed reply records useful work and resets the backoff"
    );
    socket.close().await;
    status.close().await;
}

#[tokio::test]
async fn a_close_frame_leaves_the_session_listed_and_reusable_on_the_same_socket() {
    let (base, dir, state) = spawn_agent_server().await;
    let mut socket = connect(&base).await;
    let session = launch(&mut socket).await;
    let opening = next_wait(&mut socket).await;
    answer(&mut socket, "ping").await;
    let live = collect_turn(&mut socket).await;
    let pending = next_wait(&mut socket).await;
    let run = state.agents().active(&session).expect("the run began");

    socket.send_json(&json!({ "type": "close" })).await;
    socket.send_json(&json!({ "type": "list" })).await;
    let list = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "agents")
        .await;
    assert_eq!(
        list["resumable"],
        json!([{ "session": session, "agent": "chat", "title": "ping" }])
    );
    socket
        .send_json(&json!({ "type": "resume", "session": session }))
        .await;
    let ack = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] != "agents")
        .await;
    assert_eq!(
        ack,
        json!({"type": "agent_session", "session": session, "agent": "chat"})
    );
    let history = collect_turn(&mut socket).await;
    assert_eq!(history.waits, [opening]);
    assert_eq!(history.events, live.events);
    assert!(history.deltas.is_empty());
    assert_eq!(next_wait(&mut socket).await, pending);
    answer(&mut socket, "pong").await;
    assert_eq!(delta_text(&collect_turn(&mut socket).await), "echo:pong");
    assert_eq!(state.agents().active(&session), Some(run));
    assert!(!dir.path().join("harness").exists());
    socket.close().await;
}

#[tokio::test]
async fn every_socket_gets_the_list_when_a_chat_takes_its_first_message() {
    let (base, _dir, _state) = spawn_agent_server().await;
    let mut socket = connect(&base).await;
    let mut other = connect(&base).await;
    let session = launch(&mut socket).await;
    next_wait(&mut socket).await;
    answer(&mut socket, "ping").await;
    collect_turn(&mut socket).await;

    let pushed = tokio::time::timeout(Duration::from_secs(10), other.recv_json())
        .await
        .expect("the other socket gets a list without asking");
    assert_eq!(
        (&pushed["type"], &pushed["resumable"]),
        (
            &json!("agents"),
            &json!([{ "session": session, "agent": "chat", "title": "ping" }])
        )
    );
    other.close().await;
    socket.close().await;
}

#[tokio::test]
async fn a_close_from_one_of_two_sockets_leaves_the_conversation_running_for_the_other() {
    let (base, _dir, state) = spawn_agent_server().await;
    let mut first = connect(&base).await;
    let session = launch(&mut first).await;
    next_wait(&mut first).await;
    let mut second = connect(&base).await;
    second
        .send_json(&json!({ "type": "attach", "session": session }))
        .await;
    assert_eq!(second.recv_json().await["type"], "agent_session");
    next_wait(&mut second).await;

    first.send_json(&json!({ "type": "close" })).await;
    first.close().await;
    answer(&mut second, "still here").await;
    let turn = collect_turn(&mut second).await;
    assert_eq!(
        delta_text(&turn),
        "echo:still here",
        "the other socket's conversation goes on after the first one closes it"
    );
    assert!(state.agents().active(&session).is_some());

    second.send_json(&json!({ "type": "close" })).await;
    second
        .send_json(&json!({ "type": "attach", "session": session }))
        .await;
    let joined = second
        .recv_until(Duration::from_secs(10), |frame| {
            frame["type"] == "agent_session"
        })
        .await;
    assert_eq!(joined["session"], session);
    assert_eq!(collect_turn(&mut second).await.events, turn.events);
    second.close().await;
}

#[tokio::test]
async fn prompt_files_neither_shadow_chat_nor_create_a_launch_target() {
    let (base, dir, _state) = spawn_agent_server().await;
    let folder = dir.path().join("agents");
    std::fs::create_dir(&folder).expect("fixture folder");
    for name in ["chat.md", "custom.md"] {
        std::fs::write(folder.join(name), "# A broken prompt").expect("fixture file");
    }
    let mut socket = connect(&base).await;
    for name in ["custom", "../agents/custom", "chat.md"] {
        socket
            .send_json(&json!({"type":"launch","agent":name}))
            .await;
        assert_eq!(socket.recv_json().await["type"], "error");
    }
    launch(&mut socket).await;
    next_wait(&mut socket).await;
    answer(&mut socket, "still chat").await;
    assert_eq!(
        delta_text(&collect_turn(&mut socket).await),
        "echo:still chat"
    );
    socket.close().await;
}

#[tokio::test]
async fn chat_setup_failure_releases_the_socket_and_notifies_other_tabs() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    // An empty Plugin directory is valid. A broken library fails setup
    // after the launch acknowledgement and before the first wait.
    let plugins = dir.path().join("broken-plugins");
    std::fs::create_dir(&plugins).expect("fixture directory");
    let library = format!("broken{}", std::env::consts::DLL_SUFFIX);
    std::fs::write(plugins.join(library), b"invalid library").expect("fixture library");
    let mut config = chat_config(dir.path());
    config.agents.plugins = Some(plugins);
    let provider = agent_provider(post(echo_completions)).await;
    let (_state, base) = spawn_direct_router(&config, &provider).await;
    let mut socket = connect(&base).await;
    let mut other = connect(&base).await;
    let session = launch(&mut socket).await;
    let ended = socket
        .recv_until(Duration::from_secs(10), |frame| {
            frame["type"] == "session_ended" || frame["type"] == "error"
        })
        .await;
    assert_eq!(ended["type"], "session_ended", "{ended}");
    assert_eq!(ended["session"], session);
    assert!(
        ended["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty())
    );
    let pushed = other
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "agents")
        .await;
    assert_eq!(pushed["resumable"], json!([]));
    assert_ne!(launch(&mut socket).await, session);
    other.close().await;
    socket.close().await;
}

#[tokio::test]
async fn a_fresh_process_reopens_the_workspace_with_empty_chat_history() {
    const PRIOR_SESSION: &str = "WORKSHOP_TEST_PRIOR_SESSION";
    const STATE_DIR: &str = "WORKSHOP_TEST_STATE_DIR";
    if let Ok(session) = std::env::var(PRIOR_SESSION) {
        let dir = std::path::PathBuf::from(std::env::var_os(STATE_DIR).expect("test directory"));
        let provider = agent_provider(post(echo_completions)).await;
        let (base, state) = serve_agents_in(&provider, &dir).await;
        assert!(
            state.reopen_last_workspace().await,
            "the same workspace reopens"
        );
        let mut socket = JsonSocket::connect(&format!("{base}/agents/ws")).await;
        assert_eq!(socket.recv_json().await["resumable"], json!([]));
        for kind in ["resume", "attach"] {
            socket
                .send_json(&json!({ "type": kind, "session": session }))
                .await;
            assert_eq!(socket.recv_json().await["type"], "error");
        }
        socket.close().await;
        state
            .registry()
            .state::<workshop_workspace::Workspace>()
            .expect("workspace")
            .close_backing()
            .await;
        return;
    }

    let (base, dir, state) = spawn_agent_server().await;
    let workspace = state
        .registry()
        .state::<workshop_workspace::Workspace>()
        .expect("workspace");
    workspace
        .save_as(&dir.path().join("notes.rvwork"))
        .await
        .expect("save workspace");
    let mut socket = connect(&base).await;
    let session = launch(&mut socket).await;
    next_wait(&mut socket).await;
    answer(&mut socket, "first process").await;
    collect_turn(&mut socket).await;
    next_wait(&mut socket).await;
    socket.close().await;
    assert!(
        !dir.path().join("harness").exists(),
        "chat writes no database"
    );
    assert!(state.agents().active(&session).is_some());
    workspace.close_backing().await;

    // A separate process cannot see the original map, even with the same
    // state directory and workspace while the original run still exists.
    let child = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "agents::lifecycle::a_fresh_process_reopens_the_workspace_with_empty_chat_history",
        ])
        .env(PRIOR_SESSION, &session)
        .env(STATE_DIR, dir.path())
        .output()
        .expect("fresh test process starts");
    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && stdout.contains("1 passed"),
        "{stdout} {}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(!dir.path().join("harness").exists());
}

#[tokio::test]
async fn existing_state_files_survive_list_lookup_and_discard_untouched() {
    let (base, dir, _state) = spawn_agent_server().await;
    let mut socket = connect(&base).await;
    let session = launch(&mut socket).await;
    next_wait(&mut socket).await;
    let old = dir.path().join("harness/conversations");
    std::fs::create_dir_all(&old).expect("fixture directory");
    let files = [
        old.join(format!("{session}.db")),
        old.join(format!("{session}.db-wal")),
        old.join(format!("{}.db-wal", "1".repeat(32))),
    ];
    for file in &files {
        std::fs::write(file, "untouched").expect("fixture writes");
    }
    answer(&mut socket, "hello").await;
    collect_turn(&mut socket).await;
    socket.send_json(&json!({"type":"list"})).await;
    let list = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "agents")
        .await;
    assert_eq!(
        list["resumable"],
        json!([{"session":session, "agent":"chat", "title":"hello"}])
    );
    socket
        .send_json(&json!({"type":"discard","session":session}))
        .await;
    let discarded = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] != "agents")
        .await;
    assert_eq!(discarded["type"], "discarded");
    socket
        .send_json(&json!({"type":"resume","session":session}))
        .await;
    let refused = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] != "agents")
        .await;
    assert_eq!(refused["type"], "error");
    for file in files {
        assert_eq!(
            std::fs::read_to_string(file).expect("fixture reads"),
            "untouched"
        );
    }
    socket.close().await;
}

#[tokio::test]
async fn a_discard_deletes_a_conversation_no_other_tab_holds_and_every_socket_gets_the_list() {
    let (base, dir, state) = spawn_agent_server().await;
    let mut open = connect(&base).await;
    let held = launch(&mut open).await;
    next_wait(&mut open).await;
    answer(&mut open, "ping").await;
    collect_turn(&mut open).await;
    let mut closed = connect(&base).await;
    let gone = launch(&mut closed).await;
    next_wait(&mut closed).await;
    answer(&mut closed, "pong").await;
    collect_turn(&mut closed).await;
    closed.send_json(&json!({ "type": "close" })).await;
    // The probe confirms that the server has processed the close on
    // this socket before another socket tries to discard the session.
    closed.send_json(&json!({"type": "cancel"})).await;
    let probe = closed
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "error")
        .await;
    assert_eq!(probe["message"], "cancel before a session is attached");
    assert!(state.agents().active(&gone).is_some());
    let mut picker = JsonSocket::connect(&format!("{base}/agents/ws")).await;
    picker.recv_json().await;

    picker
        .send_json(&json!({ "type": "discard", "session": held }))
        .await;
    assert_eq!(
        picker
            .recv_until(Duration::from_secs(10), |frame| frame["type"] != "agents")
            .await,
        json!({
            "type": "discard_refused",
            "session": held,
            "message": "the conversation is open in a chat tab; close that tab to delete it",
            "released": false,
        })
    );
    picker
        .send_json(&json!({ "type": "discard", "session": gone }))
        .await;
    assert_eq!(
        picker
            .recv_until(Duration::from_secs(10), |frame| frame["type"] != "agents")
            .await,
        json!({ "type": "discarded", "session": gone })
    );
    let listed = json!([{ "session": held, "agent": "chat", "title": "ping" }]);
    for socket in [&mut picker, &mut closed, &mut open] {
        let pushed = socket
            .recv_until(Duration::from_secs(10), |frame| {
                frame["type"] == "agents" && frame["resumable"] == listed
            })
            .await;
        assert_eq!(pushed["resumable"], listed);
    }
    assert_eq!(state.agents().active(&gone), None);
    assert!(state.agents().active(&held).is_some());

    open.send_json(&json!({ "type": "discard", "session": held }))
        .await;
    assert_eq!(
        open.recv_until(Duration::from_secs(10), |frame| frame["type"] != "agents")
            .await,
        json!({ "type": "discarded", "session": held })
    );
    let pushed = open
        .recv_until(Duration::from_secs(10), |frame| {
            frame["type"] == "agents" && frame["resumable"] == json!([])
        })
        .await;
    assert_eq!(pushed["resumable"], json!([]));
    assert_eq!(state.agents().active(&held), None);
    assert!(!dir.path().join("harness").exists());
    let relaunched = launch(&mut open).await;
    assert_ne!(relaunched, held);
    picker.close().await;
    closed.close().await;
    open.close().await;
}

#[tokio::test]
async fn a_server_closed_chat_refuses_late_input_and_releases_on_discard() {
    let (base, _dir, state) = spawn_agent_server().await;
    let mut socket = connect(&base).await;
    let session = launch(&mut socket).await;
    next_wait(&mut socket).await;
    let chat = state.agents().active(&session).expect("ready chat");
    assert!(state.agents().close(&session));
    chat.ended().await;
    answer(&mut socket, "too late").await;
    let refusal = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] == "error")
        .await;
    assert!(
        refusal["message"]
            .as_str()
            .is_some_and(|text| text.contains("ended"))
    );
    socket
        .send_json(&json!({"type":"discard","session":session}))
        .await;
    let frame = socket
        .recv_until(Duration::from_secs(10), |frame| frame["type"] != "agents")
        .await;
    assert_eq!(frame["type"], "discard_refused");
    assert_eq!(frame["released"], true);
    assert_ne!(launch(&mut socket).await, session);
    socket.close().await;
}
