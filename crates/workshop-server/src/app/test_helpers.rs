//! Router fixtures with isolated state directories.

use std::path::Path;

use axum::body::{Bytes, to_bytes};
use axum::response::Response;
use tempfile::TempDir;
use workshop_support::{Config, ServerConfig};

use crate::app::AppState;

pub(crate) fn config_for(state_dir: &Path) -> Config {
    Config {
        server: ServerConfig {
            state_dir: state_dir.to_path_buf(),
            ..ServerConfig::default()
        },
        ..Config::default()
    }
}

pub(crate) fn state_for() -> (AppState, TempDir) {
    let dir = TempDir::new().expect("tempdir");
    let state = AppState::new(&config_for(dir.path())).expect("state builds in tests");
    (state, dir)
}

pub(crate) async fn body_bytes(response: Response) -> Bytes {
    to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("the body is in memory already")
}
