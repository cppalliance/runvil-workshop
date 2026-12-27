//! Chat driver tests independent of the current inference backend.

use tokio::sync::broadcast::error::TryRecvError;
use workshop_agents::{
    ChatCommand, ChatEvent, Conversations, DeltaKind, FailureKind, SessionState,
};

#[tokio::test]
async fn commands_are_ordered_across_stop_and_reconnecting_readers_get_the_live_events() {
    let table = Conversations::new();
    let chat = table.open();
    let mut live = chat.subscribe_events();
    let mut previews = chat.subscribe_deltas();
    assert!(!chat.send_input("too early".into()));
    let driver = chat.clone();
    let table = &table;
    driver
        .run(|mut input| async move {
            assert!(!chat.send_input("still starting".into()));
            chat.publish(ChatEvent::AwaitingInput);
            assert!(chat.send_input("first".into()));
            chat.stop_round();
            assert!(chat.send_input("second".into()));
            assert_eq!(input.recv().await, Some(ChatCommand::Input("first".into())));
            chat.publish(ChatEvent::UserMessage("first".into()));
            chat.publish_delta(1, DeltaKind::Text, "preview".into());
            assert_eq!(input.recv().await, Some(ChatCommand::Stop));
            assert_eq!(
                input.recv().await,
                Some(ChatCommand::Input("second".into()))
            );
            chat.publish(ChatEvent::UserMessage("second".into()));
            let rejoined = table.get(chat.id()).expect("active conversation");
            assert_eq!(table.list(), [(chat.clone(), "first".to_owned())]);
            assert_eq!(rejoined.transcript(1).len(), 2);
            chat.publish(ChatEvent::Ended { failed: false });
            Ok(())
        })
        .await;
    let chat = driver;
    assert_eq!(previews.try_recv().expect("delta").reply, 1);
    let history = chat.transcript(0);
    assert_eq!(history.len(), 4);
    for event in history {
        assert_eq!(live.try_recv().expect("event"), event);
    }
    assert_eq!(live.try_recv(), Err(TryRecvError::Closed));
    assert_eq!(chat.state(), SessionState::Closed);
    assert!(!chat.send_input("too late".into()));
    assert_eq!(
        table.list(),
        [] as [(workshop_agents::Conversation, String); 0]
    );
    assert!(table.get(chat.id()).is_none());
}

#[tokio::test]
async fn turn_failures_leave_the_queue_open_but_terminal_errors_close_it() {
    let chat = Conversations::new().open();
    let mut failures = chat.subscribe_errors();
    let driver = chat.clone();
    driver
        .run(|mut input| async move {
            chat.publish(ChatEvent::AwaitingInput);
            chat.report(FailureKind::ModelTurnFailed, "try again".into());
            chat.report(FailureKind::ToolCallFailed, "tool failed".into());
            assert!(chat.send_input("retry".into()));
            assert_eq!(input.recv().await, Some(ChatCommand::Input("retry".into())));
            Err("driver failed".into())
        })
        .await;
    let chat = driver;
    for kind in [
        FailureKind::ModelTurnFailed,
        FailureKind::ToolCallFailed,
        FailureKind::Terminal,
    ] {
        assert_eq!(failures.try_recv().expect("failure").kind, kind);
    }
    assert_eq!(failures.try_recv(), Err(TryRecvError::Closed));
    assert_eq!(chat.terminal_failure().as_deref(), Some("driver failed"));
    assert!(!chat.send_input("late".into()));
}

#[tokio::test]
async fn closing_before_start_skips_setup_and_reports_no_failure() {
    let table = Conversations::new();
    let chat = table.open();
    let mut failures = chat.subscribe_errors();
    assert!(table.close(chat.id()));
    assert_eq!(chat.state(), SessionState::Closed);
    assert_eq!(failures.try_recv(), Err(TryRecvError::Closed));
    assert!(!table.close(chat.id()));
    chat.run(|_| async { panic!("setup must not run") }).await;
}

#[tokio::test]
async fn shutdown_waits_only_for_drivers_that_started() {
    let table = Conversations::new();
    let idle = table.open();
    let active = table.open();
    let mut events = active.subscribe_events();
    let drive = active.run(|_| async {
        active.publish(ChatEvent::AwaitingInput);
        std::future::pending().await
    });
    let shutdown = async {
        events.recv().await.expect("ready");
        table.close_all().await;
        assert_eq!(idle.state(), SessionState::Closed);
        assert_eq!(active.state(), SessionState::Closed);
        assert_eq!(events.try_recv(), Err(TryRecvError::Closed));
    };
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::join!(drive, shutdown);
    })
    .await
    .expect("shutdown must finish even if a driver never starts");
}

#[tokio::test]
async fn close_interrupts_the_driver_and_releases_its_queue() {
    let table = Conversations::new();
    let chat = table.open();
    let mut events = chat.subscribe_events();
    let driver = chat.clone();
    let drive = chat.run(|mut commands| async move {
        driver.publish(ChatEvent::AwaitingInput);
        commands.recv().await;
        panic!("close drops the driver without submitting a command")
    });
    let stop = async {
        events.recv().await.expect("ready");
        chat.close();
        assert_eq!(chat.state(), SessionState::Closing);
        assert!(!chat.send_input("after close".into()));
        chat.ended().await;
    };
    tokio::join!(drive, stop);
    assert_eq!(chat.state(), SessionState::Closed);
    assert!(table.get(chat.id()).is_none());
}
