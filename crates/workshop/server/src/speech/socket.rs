//! One task owns the socket, the live session and the order of all replies.

use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use futures_util::SinkExt as _;
use runvil_speech::{Error, Session};
use serde_json::Value;
use workshop_protocol::Activity;
use workshop_registry::Push;

use super::Runtime;
use super::wire::{self, Frames, Request};
use crate::error::AppError;
use crate::websocket::SocketState;

fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    // Workshop serves the desktop webview and browser over loopback HTTP.
    // Another local server on a different port is a different origin.
    headers.get(header::HOST).is_some_and(|authority| {
        origin
            .as_bytes()
            .strip_prefix(b"http://")
            .is_some_and(|value| value.eq_ignore_ascii_case(authority.as_bytes()))
    })
}

pub(super) async fn upgrade(
    State(state): State<SocketState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !state.origin_allowed(&headers) || !same_origin(&headers) {
        return AppError::CrossSite.into_response();
    }
    let Some(runtime) = state.registry().state::<Runtime>() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(64 * 1024)
        .max_frame_size(64 * 1024)
        .on_upgrade(move |socket| async move {
            tokio::select! {
                () = runtime.stop.cancelled() => (),
                result = serve(socket, &runtime, state.push()) => {
                    if let Err(error) = result {
                        tracing::debug!(%error, "dictation socket disconnected");
                    }
                }
            }
        })
}

async fn send(socket: &mut WebSocket, frame: Value) -> Result<(), axum::Error> {
    socket.send(Message::Text(frame.to_string().into())).await
}

async fn receive(socket: &mut WebSocket) -> Result<Option<Request>, axum::Error> {
    loop {
        match socket.recv().await.transpose()? {
            Some(Message::Text(text)) => {
                return serde_json::from_str(&text)
                    .map(Some)
                    .map_err(axum::Error::new);
            }
            Some(Message::Ping(_)) => socket.flush().await?,
            Some(Message::Pong(_)) => {}
            Some(Message::Close(_)) => {
                // Tungstenite queues the close reply while reading. This is
                // the last read, so flush it before dropping the socket.
                socket.flush().await?;
                return Ok(None);
            }
            Some(Message::Binary(_)) | None => return Ok(None),
        }
    }
}

async fn serve(mut socket: WebSocket, runtime: &Runtime, push: Push) -> Result<(), axum::Error> {
    let mut frames = Frames::default();
    // A panel that cancels its first press closes the connection. Stop
    // preparing immediately rather than asking the user to wait for a model.
    let speech = tokio::select! {
        _ = receive(&mut socket) => return Ok(()),
        result = runtime.ready(push.clone()) => result,
    };
    let speech = match speech {
        Ok(speech) => speech,
        Err(error) => {
            tracing::warn!(%error, "local dictation preparation failed");
            push.push_failure(
                "Dictation unavailable",
                "Check the speech download and disk space, then try again.",
                Activity::General,
            );
            return send(
                &mut socket,
                frames.error(None, "preparation_failed", "Could not prepare speech."),
            )
            .await;
        }
    };
    send(&mut socket, frames.session(None)).await?;
    let Some(Request::Update { event_id, session }) =
        tokio::time::timeout(Duration::from_secs(15), receive(&mut socket))
            .await
            .map_err(axum::Error::new)??
    else {
        return Ok(());
    };
    let Some(prompt) = wire::prompt(&session) else {
        return send(
            &mut socket,
            frames.error(
                Some(&event_id),
                "invalid_session",
                "Expected Workshop PCM and hypothesis settings.",
            ),
        )
        .await;
    };
    let mut session = match speech.listen(prompt) {
        Ok(session) => session,
        Err(error) => {
            tracing::warn!(%error, "could not start a dictation session");
            return send(
                &mut socket,
                frames.error(
                    Some(&event_id),
                    "unavailable",
                    "Could not open a speech session.",
                ),
            )
            .await;
        }
    };
    send(&mut socket, frames.session(Some(prompt))).await?;
    loop {
        tokio::select! {
            biased;
            result = session.recv() => {
                let event = result.map_err(axum::Error::new)?;
                send(&mut socket, frames.transcription(event)).await?;
            }
            request = receive(&mut socket) => {
                let Some(request) = request? else { return Ok(()) };
                handle(&mut socket, &mut session, &mut frames, request).await?;
            }
        }
    }
}

async fn handle(
    socket: &mut WebSocket,
    session: &mut Session,
    frames: &mut Frames,
    request: Request,
) -> Result<(), axum::Error> {
    match request {
        Request::Append { event_id, audio } => {
            let Some(samples) = wire::samples(&audio) else {
                session.clear().await.map_err(axum::Error::new)?;
                return send(
                    socket,
                    frames.error(Some(&event_id), "invalid_audio", "Expected PCM16 audio."),
                )
                .await;
            };
            let code = match session.append(&samples).await {
                Ok(_) => return Ok(()),
                Err(Error::Capacity(_)) => "too_much_unfinalized_audio",
                Err(Error::Closed) => return Err(axum::Error::new(Error::Closed)),
                Err(_) => "precommit_transcription_failed",
            };
            // The editor stops capture and commits the audio already accepted.
            send(
                socket,
                frames.error(
                    Some(&event_id),
                    code,
                    "Stop capture and finish the current recording.",
                ),
            )
            .await
        }
        Request::Commit { event_id } => match session.commit().await {
            Ok(take) => {
                for frame in frames.committed(take) {
                    send(socket, frame).await?;
                }
                Ok(())
            }
            Err(error) => {
                // A rejected commit rolls the editor back. Never let a later
                // recording inherit the rejected take's samples.
                session.clear().await.map_err(axum::Error::new)?;
                tracing::debug!(%error, "dictation commit rejected");
                send(
                    socket,
                    frames.error(
                        Some(&event_id),
                        "commit_failed",
                        "Could not commit this recording.",
                    ),
                )
                .await
            }
        },
        Request::Clear { event_id } => {
            if let Err(error) = session.clear().await {
                send(
                    socket,
                    frames.error(
                        Some(&event_id),
                        "clear_failed",
                        "Could not discard this recording.",
                    ),
                )
                .await?;
                return Err(axum::Error::new(error));
            }
            send(socket, frames.cleared()).await
        }
        Request::Update { event_id, .. } => {
            send(
                socket,
                frames.error(
                    Some(&event_id),
                    "session_active",
                    "The session is already configured.",
                ),
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_different_loopback_port_cannot_start_preparation() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "127.0.0.1:9000".parse().expect("authority"));
        assert!(same_origin(&headers));
        for (url, allowed) in [
            ("http://127.0.0.1:9000", true),
            ("http://127.0.0.1:9001", false),
            ("http://localhost:9000", false),
            ("null", false),
        ] {
            headers.insert(header::ORIGIN, url.parse().expect("origin"));
            assert_eq!(same_origin(&headers), allowed);
        }
    }
}
