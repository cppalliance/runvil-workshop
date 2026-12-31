//! Direct picker selection, refresh and recovery over `/ws`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::response::IntoResponse;
use tokio::sync::Notify;

use super::*;
use crate::common::PROVIDER_KEY;

#[tokio::test]
async fn selecting_a_model_updates_all_tabs_and_refusals_keep_the_pick() {
    let (url, _dir, state) = spawn_session_server(two_models()).await;
    let mut socket = ready_socket(&url).await;
    let mut observer = ready_socket(&url).await;
    socket
        .send_json(&json!({"type":"select_model","model":"openai/team/beta"}))
        .await;
    for tab in [&mut socket, &mut observer] {
        assert_eq!(
            tab.recv_json().await,
            json!({"type":"workbench","selected":"openai/team/beta","chat_ready":true})
        );
    }
    socket
        .send_json(&json!({"type":"select_model","model":"team/beta","id":3}))
        .await;
    let unknown = socket.recv_json().await;
    assert_eq!(unknown["type"], "error");
    assert_eq!(unknown["id"], 3);
    assert!(
        unknown["message"]
            .as_str()
            .expect("reason")
            .contains("unknown model")
    );
    socket.send_json(&json!({"type":"select_model"})).await;
    let missing = socket.recv_json().await;
    assert_eq!(missing["type"], "error");
    assert!(
        missing["message"]
            .as_str()
            .expect("reason")
            .contains("model")
    );
    assert_eq!(
        state
            .menu()
            .latest()
            .expect("selection")
            .selected_model
            .as_deref(),
        Some("openai/team/beta")
    );
    socket.close().await;
    observer.close().await;
}

#[tokio::test]
async fn a_declined_refresh_clears_the_picker_and_a_retry_updates_every_session() {
    let requests = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&requests);
    let models = get(move || async move {
        match calls.fetch_add(1, Ordering::Relaxed) {
            0 => axum::Json(provider_models(&["initial"])).into_response(),
            1 => (StatusCode::UNAUTHORIZED, format!("declined {PROVIDER_KEY}")).into_response(),
            _ => axum::Json(provider_models(&["restored"])).into_response(),
        }
    });
    let (url, _dir, state) = spawn_session_server(models).await;
    let mut socket = ready_socket(&url).await;
    let mut observer = ready_socket(&url).await;
    assert_eq!(
        requests.load(Ordering::Relaxed),
        1,
        "joining replays the catalog"
    );
    socket
        .send_json(&json!({"type":"refresh_models","id":4}))
        .await;
    let error = next_frame(&mut socket, "error").await;
    assert_eq!(error["id"], 4);
    assert!(!error.to_string().contains(PROVIDER_KEY));
    assert!(
        error["message"]
            .as_str()
            .expect("reason")
            .contains("Refresh models")
    );
    let catalog = next_frame(&mut observer, "models").await;
    assert_eq!(catalog["models"], json!([]));
    let menu = next_frame(&mut observer, "workbench").await;
    assert_eq!(
        menu,
        json!({"type":"workbench","selected":null,"chat_ready":false})
    );
    assert!(!state.menu().latest().expect("unavailable").chat_ready);

    socket
        .send_json(&json!({"type":"refresh_models","id":5}))
        .await;
    for tab in [&mut socket, &mut observer] {
        let catalog = tab
            .recv_until(RECV_TIMEOUT, |frame| {
                assert_ne!(frame["type"], "error", "{frame}");
                frame["type"] == "models" && frame["models"][0]["id"] == "openai/restored"
            })
            .await;
        assert!(!catalog.to_string().contains(PROVIDER_KEY));
        let menu = next_frame(tab, "workbench").await;
        assert_eq!(
            menu,
            json!({"type":"workbench","selected":"openai/restored","chat_ready":true})
        );
    }
    assert_eq!(requests.load(Ordering::Relaxed), 3);
    socket.close().await;
    observer.close().await;
}

#[tokio::test]
async fn a_pending_refresh_refuses_a_duplicate_but_accepts_selection() {
    let requests = Arc::new(AtomicUsize::new(0));
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (calls, waiting, held) = (
        Arc::clone(&requests),
        Arc::clone(&started),
        Arc::clone(&release),
    );
    let models = get(move || async move {
        if calls.fetch_add(1, Ordering::Relaxed) == 1 {
            waiting.notify_one();
            held.notified().await;
        }
        axum::Json(provider_models(&["alpha", "beta"]))
    });
    let (url, _dir, state) = spawn_session_server(models).await;
    let mut socket = ready_socket(&url).await;
    socket
        .send_json(&json!({"type":"refresh_models","id":6}))
        .await;
    tokio::time::timeout(RECV_TIMEOUT, started.notified())
        .await
        .expect("refresh starts");
    socket
        .send_json(&json!({"type":"refresh_models","id":7}))
        .await;
    let error = next_frame(&mut socket, "error").await;
    assert_eq!(error["id"], 7);
    assert!(
        error["message"]
            .as_str()
            .expect("reason")
            .contains("already in progress")
    );
    socket
        .send_json(&json!({"type":"select_model","model":"openai/beta"}))
        .await;
    let menu = next_frame(&mut socket, "workbench").await;
    assert_eq!(menu["selected"], "openai/beta");
    release.notify_one();
    next_frame(&mut socket, "models").await;
    assert_eq!(requests.load(Ordering::Relaxed), 2);
    assert_eq!(
        state
            .menu()
            .latest()
            .expect("retained menu")
            .selected_model
            .as_deref(),
        Some("openai/beta")
    );
    socket.close().await;
}
