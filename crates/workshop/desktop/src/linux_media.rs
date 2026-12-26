//! Linux microphone permission for the workshop window.
//!
//! WebKitGTK ships two defaults that together break voice dictation:
//! `enable-media-stream` is off, and the stock `permission-request` handler
//! denies every request it never saw a listener override, including
//! microphone/camera grabs. Neither is fixable from outside the embedding
//! application, so the session opts in here and allows audio-only requests
//! while the webview displays the Workshop origin.

use anyhow::Context as _;
use tauri::WebviewWindow;
use url::Origin;
use webkit2gtk::{
    PermissionRequestExt as _, SettingsExt as _, UserMediaPermissionRequest,
    UserMediaPermissionRequestExt as _, WebViewExt as _, glib::Cast as _,
};

use crate::navigation::allow_microphone;

/// Enables media capture on the window's webview and connects the
/// permission handler for the webview's lifetime.
///
/// # Errors
/// Returns an error when the closure cannot be dispatched to the webview's
/// thread; the caller logs it and the mic stays unavailable, nothing else
/// breaks.
pub(crate) fn grant_media_permissions(
    window: &WebviewWindow,
    server: Origin,
) -> anyhow::Result<()> {
    window
        .with_webview(move |webview| {
            let webview = webview.inner();
            if let Some(settings) = webview.settings() {
                settings.set_enable_media_stream(true);
            }
            webview.connect_permission_request(move |view, request| {
                let Some(request) = request.downcast_ref::<UserMediaPermissionRequest>() else {
                    return false;
                };
                if view.uri().is_some_and(|page| {
                    allow_microphone(
                        &server,
                        &page,
                        request.is_for_audio_device(),
                        request.is_for_video_device(),
                    )
                }) {
                    request.allow();
                } else {
                    request.deny();
                }
                true
            });
        })
        .context("dispatch the media permission setup to the webview thread")
}
