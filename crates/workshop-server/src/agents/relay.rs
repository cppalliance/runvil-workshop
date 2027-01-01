//! Explicit gateway model refresh for HTTP callers and the shared picker.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use workshop_protocol::ErrorEnvelope;
use workshop_support::envelope_response;

use crate::direct::{Direct, model_record};
use crate::websocket::SocketState;

pub(super) async fn models(State(state): State<SocketState>) -> Response {
    let Some(direct) = state.registry().state::<Direct>() else {
        return unavailable("The direct model service is unavailable.".into());
    };
    match direct.refresh().await {
        Ok(models) => {
            let data: Vec<_> = models.iter().map(model_record).collect();
            Json(json!({"object": "list", "data": data})).into_response()
        }
        Err(message) => unavailable(message),
    }
}

fn unavailable(message: String) -> Response {
    envelope_response(
        StatusCode::SERVICE_UNAVAILABLE,
        &ErrorEnvelope::new(message, "models_unavailable"),
    )
}

#[cfg(test)]
#[path = "relay-tests.rs"]
mod tests;
