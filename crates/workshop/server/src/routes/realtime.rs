//! Same-origin Realtime transcription in the Workshop process.
//!
//! A browser `Origin` must match the request's own authority - same host
//! (IP compared by value, domain compared ASCII case-insensitively) and the
//! same explicit port. An absent `Origin` denotes a native client, which is
//! admitted as long as the request authority is present and valid. Missing
//! or malformed values fail closed.

use std::net::IpAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::WebSocketUpgrade;
use axum::http::uri::Authority;
use axum::http::{HeaderMap, HeaderName, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use runvil_speech::assets::{AssetStore, Runtime};
use runvil_speech::{SpeechConfig, SpeechEndpoint};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use workshop_registry::{
    BackgroundTaskAdapter, Registration, Registry, RouteRegistrarAdapter, ShutdownHandle,
};

#[derive(Clone, Default)]
struct Dictation {
    speech: SpeechEndpoint,
    requested: Arc<Notify>,
}

pub(crate) fn register(registry: &Registry) -> [Registration; 2] {
    let state = Dictation::default();
    let routes = state.clone();
    [
        registry.register_routes(Arc::new(RouteRegistrarAdapter::new(move || {
            routes.router()
        }))),
        registry.register_task(Arc::new(BackgroundTaskAdapter::new(move || state.start()))),
    ]
}

impl Dictation {
    fn router(&self) -> Router {
        Router::new()
            .route("/v1/realtime", get(upgrade))
            .with_state(self.clone())
    }

    fn start(&self) -> ShutdownHandle {
        let cancel = CancellationToken::new();
        let stop = cancel.clone().drop_guard();
        let state = self.clone();
        let loader = tokio::spawn(async move {
            tokio::select! {
                () = cancel.cancelled() => return,
                () = state.requested.notified() => {}
            }
            // Keep the first download and model construction off the server
            // runtime. The browser already retries while the endpoint is busy.
            match tokio::task::spawn_blocking(move || state.load(&cancel)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) if error.code == runvil_speech::ErrorCode::Canceled => {}
                Ok(Err(error)) => tracing::warn!(%error, "local dictation unavailable"),
                Err(error) => tracing::error!(%error, "dictation loader failed"),
            }
        });
        let speech = self.speech.clone();
        ShutdownHandle::new(move || async move {
            drop(stop);
            if let Err(error) = speech.shutdown_async().await {
                tracing::error!(%error, "dictation shutdown failed");
            }
            if let Err(error) = loader.await {
                tracing::error!(%error, "dictation task failed");
            }
        })
    }

    fn load(&self, cancel: &CancellationToken) -> Result<(), runvil_speech::Error> {
        self.speech.load_initial(
            || {
                let root = AssetStore::default_root()?;
                SpeechConfig::pinned(&AssetStore::new(root), Runtime::for_host()?, None, cancel)
                    .map(Some)
            },
            None,
            cancel,
        )
    }
}

async fn upgrade(
    State(state): State<Dictation>,
    uri: Uri,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    // Thirty seconds of mono 24 kHz PCM16 fit in 2 MiB including Base64
    // and the JSON envelope.
    const MAX_EVENT: usize = 2 * 1024 * 1024;
    let Ok(origin) = single_header(&headers, header::ORIGIN) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let authority = match uri.authority() {
        Some(authority) => Some(authority.as_str()),
        None => match single_header(&headers, header::HOST) {
            Ok(authority) => authority,
            Err(()) => return StatusCode::FORBIDDEN.into_response(),
        },
    };
    if !same_origin_authority_allowed(origin, authority) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if ws.requested_protocols().next().is_some() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    state.requested.notify_one();
    state
        .speech
        .upgrade_realtime(ws.max_frame_size(MAX_EVENT).max_message_size(MAX_EVENT))
}

fn single_header(headers: &HeaderMap, name: HeaderName) -> Result<Option<&str>, ()> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(());
    }
    first.to_str().map(Some).map_err(|_| ())
}

/// Whether a Workshop WebSocket `Origin` matches its request authority.
///
/// An absent `Origin` denotes a native client, but the request authority
/// must still be present and valid. A browser `Origin` must be an exact
/// HTTP origin whose normalized authority equals the validated request
/// authority. Missing or malformed values and host or port mismatches fail
/// closed.
fn same_origin_authority_allowed(origin: Option<&str>, request_authority: Option<&str>) -> bool {
    let Some(request) = request_authority.and_then(parse_authority) else {
        return false;
    };
    origin.is_none_or(|origin| {
        let Some((scheme, authority)) = origin.split_once("://") else {
            return false;
        };
        if !scheme.eq_ignore_ascii_case("http") {
            return false;
        }
        let Some(origin) = parse_authority(authority) else {
            return false;
        };
        if origin.port_u16() != request.port_u16() {
            return false;
        }
        let parse_ip = |host: &str| {
            host.strip_prefix('[')
                .and_then(|host| host.strip_suffix(']'))
                .unwrap_or(host)
                .parse::<IpAddr>()
                .ok()
        };
        match (parse_ip(origin.host()), parse_ip(request.host())) {
            (Some(left), Some(right)) => left == right,
            (None, None) => origin.host().eq_ignore_ascii_case(request.host()),
            _ => false,
        }
    })
}

/// Parses an authority and rejects ports outside the `u16` range.
fn parse_authority(authority: &str) -> Option<Authority> {
    let port = if let Some(bracketed) = authority.strip_prefix('[') {
        let close = bracketed.find(']')?;
        match &bracketed[close + 1..] {
            "" => None,
            suffix => Some(suffix.strip_prefix(':')?),
        }
    } else {
        match authority.split_once(':') {
            Some((host, port)) if !host.is_empty() && !port.contains(':') => Some(port),
            Some(_) => return None,
            None => None,
        }
    };
    if authority.contains('@')
        || port.is_some_and(|port| port.is_empty() || port.parse::<u16>().is_err())
    {
        return None;
    }
    let authority = authority.parse::<Authority>().ok()?;
    if authority.host().is_empty() {
        return None;
    }
    Some(authority)
}

#[cfg(test)]
#[path = "realtime-tests.rs"]
mod tests;
