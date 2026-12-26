//! On-demand local dictation. Each socket owns its session. The first
//! successful preparation supplies the shared workers until server shutdown.

#[cfg(test)]
mod editor_tests;
mod socket;
mod wire;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::routing::get;
use runvil_speech::{CancellationToken, Progress, Speech};
use tokio::sync::OnceCell;
use workshop_protocol::Activity;
use workshop_registry::{
    BackgroundTaskAdapter, Push, Registration, Registry, RouteRegistrarAdapter, ShutdownHandle,
};

use crate::websocket::SocketState;

#[derive(Debug)]
struct Runtime {
    cache: PathBuf,
    speech: OnceCell<Speech>,
    stop: CancellationToken,
}

pub(crate) fn register(
    registry: &Registry,
    state: &SocketState,
    cache: PathBuf,
) -> [Registration; 3] {
    let runtime = Arc::new(Runtime {
        cache,
        speech: OnceCell::new(),
        stop: CancellationToken::new(),
    });
    let service = registry.register_state(runtime.clone());
    let state = state.clone();
    let routes = registry.register_routes(Arc::new(RouteRegistrarAdapter::new(move || {
        Router::new()
            .route("/v1/realtime", get(socket::upgrade))
            .with_state(state.clone())
    })));
    let shutdown = registry.register_task(Arc::new(BackgroundTaskAdapter::new(move || {
        let runtime = runtime.clone();
        ShutdownHandle::new(move || async move {
            runtime.stop.cancel();
            if let Some(speech) = runtime.speech.get()
                && let Err(error) = speech.shutdown().await
            {
                tracing::warn!(%error, "could not drain dictation workers");
            }
        })
    })));
    [service, routes, shutdown]
}

impl Runtime {
    async fn ready(&self, push: Push) -> Result<&Speech, runvil_speech::Error> {
        self.speech
            .get_or_try_init(|| async {
                // A cancelled initializer leaves the cell open for the next
                // requester. Only the initializer owns progress and its token.
                let _busy = Preparation(push.clone());
                let cancel = self.stop.child_token();
                let _cancel_on_drop = cancel.clone().drop_guard();
                push.push_busy(
                    "Preparing dictation",
                    "Loading local speech",
                    Activity::General,
                );
                let updates = push.clone();
                let active = cancel.clone();
                let previous = Mutex::new(String::new());
                let progress = move |event: Progress| {
                    if active.is_cancelled() {
                        return;
                    }
                    let label = if let Some(total) = event.total.filter(|total| *total > 0) {
                        let percent = event.downloaded.saturating_mul(100) / total;
                        format!("{} {percent}%", event.label)
                    } else {
                        event.label
                    };
                    // The downloader reports every network chunk. Only a
                    // change to the displayed stage or percentage needs a frame.
                    let mut last = previous.lock().unwrap_or_else(PoisonError::into_inner);
                    if *last != label {
                        last.clone_from(&label);
                        updates.push_busy(label, "Preparing local dictation", Activity::General);
                    }
                };
                Speech::prepare(&self.cache, progress, cancel).await
            })
            .await
    }
}

/// Clear the progress indicator even when the requesting panel disappears.
struct Preparation(Push);

impl Drop for Preparation {
    fn drop(&mut self) {
        self.0.push_idle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_helpers::state_for;
    use runvil_speech::test_fixtures::{ScriptedDecoder, ScriptedModelFactory, scripted_service};

    #[tokio::test]
    async fn a_cold_start_can_fail_and_retry_without_replacing_the_service() {
        let (state, _dir) = state_for();
        let runtime = state
            .registry()
            .state::<Runtime>()
            .expect("runtime registered");
        assert!(runtime.speech.get().is_none());
        assert!(!runtime.cache.exists());
        // Block the cache before the first download, regardless of platform.
        std::fs::write(&runtime.cache, b"occupied").expect("block cache directory");
        assert!(runtime.ready(state.push()).await.is_err());
        assert!(runtime.speech.get().is_none());
        assert!(!state.status().latest().expect("preparation status").busy);

        let factory =
            ScriptedModelFactory::new(ScriptedDecoder::new()).with_final(ScriptedDecoder::new());
        runtime
            .speech
            .set(scripted_service(factory, 15, 500).expect("workers"))
            .expect("failed initializer released the slot");
        let first = runtime.ready(state.push()).await.expect("warm runtime");
        let second = runtime.ready(state.push()).await.expect("shared runtime");
        assert!(std::ptr::eq(first, second));
        let one = first.listen("").expect("first session");
        let two = second.listen("").expect("second session");
        first.shutdown().await.expect("drain with both panels open");
        drop((one, two));
        assert!(matches!(
            second.listen(""),
            Err(runvil_speech::Error::Closed)
        ));
    }
}
