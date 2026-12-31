//! App state tests: boot-time workspace reopening, auth headers, defaults, and route refusals.

use super::*;

use super::test_helpers::{body_bytes, config_for, state_for};

/// The `last-workspace` pointer file inside `state_dir`.
fn pointer_path(state_dir: &std::path::Path) -> std::path::PathBuf {
    state_dir.join("last-workspace")
}

/// Builds state anchored at `state_dir`, reopens the last workspace the
/// way boot does, and returns the state with whether anything reopened.
async fn booted_state(state_dir: &std::path::Path) -> (AppState, bool) {
    let config = config_for(state_dir);
    let state = AppState::new(&config).expect("boot never fails on the pointer");
    let reopened = state.reopen_last_workspace().await;
    (state, reopened)
}

/// `GET /workspace/file/current` through the full router, parsed.
async fn current_file(state: AppState) -> serde_json::Value {
    use tower::ServiceExt as _;

    let request = axum::http::Request::builder()
        .uri("/workspace/file/current")
        .body(axum::body::Body::empty())
        .expect("static request parts are valid");
    let response = router(state)
        .oneshot(request)
        .await
        .expect("the router is infallible");
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    serde_json::from_slice(&body_bytes(response).await).expect("the body is JSON")
}

#[tokio::test]
async fn boot_reopens_the_workspace_the_pointer_names() {
    let state_dir = tempfile::TempDir::new().expect("tempdir");
    let home = tempfile::TempDir::new().expect("tempdir");
    let root = tempfile::TempDir::new().expect("tempdir");
    let file = home.path().join("mine.rvwork");
    // Author the file in a previous "run", then let go of it.
    let author = Workspace::new();
    let granted = author.grant(root.path()).expect("grant the root");
    author.save_as(&file).await.expect("save as creates");
    author.close_backing_for_test().await;
    std::fs::write(
        pointer_path(state_dir.path()),
        file.to_string_lossy().as_bytes(),
    )
    .expect("the pointer writes");

    let (state, reopened) = booted_state(state_dir.path()).await;
    assert!(reopened, "boot follows the pointer");

    let current = current_file(state).await;
    assert_eq!(current["path"], serde_json::json!(file));
    assert_eq!(current["name"], "mine");
    assert_eq!(
        current["grants"],
        serde_json::json!([{ "path": granted, "exists": true }]),
        "the file's grants are live before the listener serves"
    );
}

#[tokio::test]
async fn boot_with_corrupt_pointer_bytes_starts_ephemeral() {
    let state_dir = tempfile::TempDir::new().expect("tempdir");
    std::fs::write(pointer_path(state_dir.path()), [0xff, 0xfe, 0x00, 0xc3])
        .expect("the corrupt pointer writes");

    let (state, reopened) = booted_state(state_dir.path()).await;
    assert!(!reopened, "garbage names no workspace");

    let current = current_file(state).await;
    assert_eq!(current["path"], serde_json::Value::Null);
    assert_eq!(current["grants"], serde_json::json!([]));
}

#[tokio::test]
async fn boot_with_a_pointer_to_a_vanished_file_starts_ephemeral() {
    let state_dir = tempfile::TempDir::new().expect("tempdir");
    let home = tempfile::TempDir::new().expect("tempdir");
    let gone = home.path().join("gone.rvwork");
    std::fs::write(
        pointer_path(state_dir.path()),
        gone.to_string_lossy().as_bytes(),
    )
    .expect("the pointer writes");

    let (state, reopened) = booted_state(state_dir.path()).await;
    assert!(!reopened, "a vanished target cannot reopen");

    let current = current_file(state).await;
    assert_eq!(current["path"], serde_json::Value::Null);
    assert!(!gone.exists(), "boot never creates the pointed file");
}

#[tokio::test]
async fn boot_with_a_pointer_to_an_alien_database_starts_ephemeral() {
    let state_dir = tempfile::TempDir::new().expect("tempdir");
    let home = tempfile::TempDir::new().expect("tempdir");
    let alien = home.path().join("alien.rvwork");
    workshop_workspace::create_alien_database_for_test(&alien)
        .await
        .expect("the alien database creates");
    std::fs::write(
        pointer_path(state_dir.path()),
        alien.to_string_lossy().as_bytes(),
    )
    .expect("the pointer writes");

    let (state, reopened) = booted_state(state_dir.path()).await;
    assert!(!reopened, "a refused file does not reopen");

    let current = current_file(state).await;
    assert_eq!(current["path"], serde_json::Value::Null);
    assert_eq!(current["grants"], serde_json::json!([]));
}

#[test]
fn default_bind_is_loopback_port_7910() {
    assert_eq!(workshop_support::DEFAULT_ADDR, "127.0.0.1:7910");
}

#[test]
fn boot_without_the_user_state_subsystem_fails_naming_its_store() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let config = config_for(dir.path());
    let error = state_omitting(&config, Omit::UserState)
        .expect_err("boot fails when the user-state subsystem never registers");
    let cause = std::error::Error::source(&error)
        .expect("the composition failure reports the registry's cause");
    assert!(
        cause.to_string().contains("UserStateStore"),
        "the failure's cause names the missing store: {error}: {cause}"
    );
}

#[test]
fn startup_sweeps_orphaned_temp_files_from_the_state_directory() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    // Residue of a write that crashed between its temp file and its
    // rename in a previous run.
    let orphan = dir.path().join("workshop-state.json.42-7.rv-tmp");
    std::fs::write(&orphan, "partial").expect("the simulated crash residue writes");
    let config = config_for(dir.path());
    let _state = AppState::new(&config).expect("state builds");
    assert!(
        !orphan.exists(),
        "state construction sweeps orphaned temp files from the state directory"
    );
}

/// A plain GET to `/ws` without upgrade headers is rejected with 400,
/// which proves the sessions subsystem's route is mounted through the
/// registry; the WebSocket flow is covered by the integration binary's
/// `session` modules over a live socket.
#[tokio::test]
async fn ws_route_rejects_a_non_upgrade_get() {
    use tower::ServiceExt as _;

    let (state, _state_dir) = state_for();
    let request = axum::http::Request::builder()
        .uri("/ws")
        .body(axum::body::Body::empty())
        .expect("static request parts are valid");
    let response = router(state)
        .oneshot(request)
        .await
        .expect("the router is infallible");
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
}

/// The router mounts no `/chat` route: a `POST /chat` answers 404.
#[tokio::test]
async fn post_chat_is_absent_and_answers_not_found() {
    use tower::ServiceExt as _;

    let (state, _state_dir) = state_for();
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/chat")
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(
            r#"{"model":"test-model","messages":[{"role":"user","content":"ping"}]}"#,
        ))
        .expect("static request parts are valid");
    let response = router(state)
        .oneshot(request)
        .await
        .expect("the router is infallible");
    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn health_returns_serving() {
    use tower::ServiceExt as _;

    let (state, _state_dir) = state_for();
    let request = axum::http::Request::builder()
        .uri("/health")
        .body(axum::body::Body::empty())
        .expect("static request parts are valid");
    let response = router(state)
        .oneshot(request)
        .await
        .expect("the router is infallible");
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .expect("the health handler sets content-type");
    assert_eq!(content_type, "application/json");
    assert_eq!(&body_bytes(response).await[..], br#"{"status":"serving"}"#);
}
