//! Socket subscriptions precede driver startup and survive a fast failure.

use tokio::sync::broadcast::error::TryRecvError;
use workshop_agents::{Conversations, FailureKind};

use super::*;
use crate::agents::LaunchRefusal;

#[path = "socket_frames-tests.rs"]
mod frames;

#[test]
fn an_unusable_gateway_renders_its_own_message_alone() {
    assert_eq!(
        render_message(&LaunchRefusal::GatewayUnusable, true),
        "agent sessions need a usable gateway binding; check the gateway base URL and key"
    );
}

#[tokio::test]
async fn an_early_driver_failure_is_retained_for_the_launching_socket() {
    let chat = Conversations::new().open();
    let mut receivers = Receivers::subscribe(&chat);
    chat.run(|_| async { Err("chat setup failed".to_owned()) })
        .await;
    assert_eq!(
        chat.subscribe_errors().try_recv(),
        Err(TryRecvError::Closed)
    );
    assert_eq!(
        chat.terminal_failure().as_deref(),
        Some("chat setup failed")
    );
    let failure = receivers
        .errors
        .try_recv()
        .expect("the launch's receiver kept the failure");
    assert_eq!(failure.kind, FailureKind::Terminal);
    assert_eq!(failure.message, "chat setup failed");
}
