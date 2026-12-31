//! Workshop's real window, driven the way a person uses it: a message
//! typed in the chat box gets a reply from the local fixture, and closing
//! the window stops the embedded server.
//!
//! The tests drive the window through `tauri-driver`, Tauri's WebDriver
//! server, which needs WebKit's own driver (`WebKitWebDriver`) on Linux.
//! Workshop runs on a display and a message bus of its own, so no window
//! opens on the person's screen. Both tests are ignored unless asked for.
//!
//! ```text
//! RUNVIL_E2E_WORKSHOP_BIN=<path to runvil-workshop> \
//!     cargo nextest run -p workshop-server -E 'test(live_window::)' --run-ignored ignored-only
//! ```

// clippy.toml's allow-expect-in-tests covers #[test] functions only, not
// the helpers they share; failing a test by panicking with the invariant
// named is exactly what these are for.
#![expect(
    clippy::expect_used,
    reason = "test helpers fail by panicking with the invariant named"
)]

use std::time::Duration;

use serde_json::{Value, json};

use crate::live::local_provider;
use crate::live_program::{OwnSession, STEP, own_session, settings_folder, workshop_program};

/// The chat box a person types in.
const CHAT_BOX: &str = ".ws-prompt-input__editor";

/// The chat box's round button. Its `data-action` names what Enter does:
/// `idle` while the agent's run has not started, and `send` once it has.
const ACTION_BUTTON: &str = ".ws-agent-session__action";

/// The Close button of the title bar Workshop draws.
const CLOSE_BUTTON: &str = "button.ws-window-titlebar__control[aria-label=\"Close\"]";

/// The key a WebDriver client sends for Enter.
const ENTER: &str = "\u{e007}";

/// A port nothing listens on at the moment it is picked.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("a loopback port binds")
        .local_addr()
        .expect("the bound port reads back")
        .port()
}

/// Workshop's window under `tauri-driver`, with the session that holds
/// the driver, the display, and Workshop itself.
struct Window {
    client: reqwest::Client,
    session_url: String,
    _own: OwnSession,
    _folder: tempfile::TempDir,
}

impl Window {
    /// Start `tauri-driver` and Workshop in an isolated desktop session.
    async fn open() -> Window {
        let provider = local_provider().await;
        let program = workshop_program();
        let folder = settings_folder();
        let (port, native) = (free_port(), free_port());
        let own = own_session(
            folder.path(),
            &provider,
            &[
                "tauri-driver",
                "--port",
                &port.to_string(),
                "--native-port",
                &native.to_string(),
            ],
        );
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("driver client");
        let driver = format!("http://127.0.0.1:{port}");
        let opened: Value = tokio::time::timeout(STEP, async {
            loop {
                let opened = client
                    .post(format!("{driver}/session"))
                    .json(&json!({ "capabilities": { "alwaysMatch": {
                        "browserName": "wry",
                        "tauri:options": { "application": program },
                    } } }))
                    .send()
                    .await;
                if let Ok(opened) = opened
                    && let Ok(body) = opened.json::<Value>().await
                {
                    return body;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        })
        .await
        .expect("tauri-driver answers within the deadline");
        let session = opened["value"]["sessionId"]
            .as_str()
            .unwrap_or_else(|| panic!("tauri-driver opens Workshop's window: {opened}"));
        Window {
            client,
            session_url: format!("{driver}/session/{session}"),
            _own: own,
            _folder: folder,
        }
    }

    /// Sends one WebDriver command and returns its `value`. A command
    /// the driver refuses is answered with an error status and the reason
    /// in `value`, and that is an error here, as is a command that cannot
    /// be sent or answered.
    async fn command(&self, path: &str, body: Value) -> Result<Value, String> {
        let answer = self
            .client
            .post(format!("{}/{path}", self.session_url))
            .json(&body)
            .send()
            .await
            .map_err(|error| format!("`{path}` was not answered: {error}"))?;
        let status = answer.status();
        let answer: Value = answer
            .json()
            .await
            .map_err(|error| format!("`{path}` was answered with no JSON: {error}"))?;
        if status.is_success() {
            Ok(answer["value"].clone())
        } else {
            Err(format!(
                "`{path}` was refused with {status}: {}",
                answer["value"]
            ))
        }
    }

    /// Runs `script` in the window's page and returns what it returns.
    async fn script(&self, script: &str) -> Value {
        self.command("execute/sync", json!({ "script": script, "args": [] }))
            .await
            .expect("the window runs the script")
    }

    /// Waits until `script` returns something other than null, false, or
    /// an empty string, and returns it.
    async fn when(&self, script: &str) -> Value {
        tokio::time::timeout(STEP, async {
            loop {
                let value = self.script(script).await;
                let empty = value.is_null()
                    || value == json!(false)
                    || value.as_str().is_some_and(|text| text.trim().is_empty());
                if !empty {
                    return value;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("`{script}` gives a value within the deadline"))
    }

    /// The selected slug signals that discovery has reached the UI.
    async fn names_model(&self, model: &str) {
        let named = self
            .when(&format!(
                "var picker = document.querySelector('.ws-model-picker-trigger__label'); \
                 return picker && picker.textContent.trim() === {model:?};"
            ))
            .await;
        assert_eq!(named, json!(true));
    }

    /// The id of the one element `css` selects.
    async fn element(&self, css: &str) -> String {
        let found = self
            .command("element", json!({ "using": "css selector", "value": css }))
            .await
            .expect("the window looks for the element");
        found
            .as_object()
            .and_then(|ids| ids.values().next())
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("the window has an element for `{css}`: {found}"))
            .to_owned()
    }
}

#[tokio::test]
#[ignore = "needs RUNVIL_E2E_WORKSHOP_BIN, tauri-driver and WebKitWebDriver"]
async fn a_message_typed_in_the_workshop_window_gets_a_reply_in_the_chat_panel() {
    let window = Window::open().await;
    window.names_model("openai/smoke").await;
    // Enter sends nothing until the agent's run has started, so a message
    // typed before that stays in the chat box.
    let ready = window
        .when(&format!(
            "var button = document.querySelector({ACTION_BUTTON:?}); \
             return button && button.dataset.action === 'send';"
        ))
        .await;
    assert_eq!(ready, json!(true));

    let typed = "Reply with one short greeting.";
    let chat_box = window.element(CHAT_BOX).await;
    window
        .command(
            &format!("element/{chat_box}/value"),
            json!({ "text": typed }),
        )
        .await
        .expect("the chat box takes the text");
    window
        .command(
            &format!("element/{chat_box}/value"),
            json!({ "text": ENTER }),
        )
        .await
        .expect("the chat box takes Enter");

    let reply = window
        .when(&format!(
            "var rows = document.querySelectorAll('.ws-transcript .ws-markdown-row'); \
             var button = document.querySelector({ACTION_BUTTON:?}); \
             return rows.length && button && button.dataset.action === 'send' \
                ? rows[rows.length - 1].textContent : '';"
        ))
        .await;
    let shown = window
        .script("return document.querySelector('.ws-human-message__text').textContent;")
        .await;
    assert_eq!(shown, json!(typed), "the chat panel shows what was typed");
    assert_eq!(
        reply.as_str().expect("assistant message").trim(),
        format!("echo:{typed}")
    );
}

#[tokio::test]
#[ignore = "needs RUNVIL_E2E_WORKSHOP_BIN, tauri-driver and WebKitWebDriver"]
async fn closing_workshops_window_stops_serving_the_page() {
    let window = Window::open().await;
    window.names_model("openai/smoke").await;
    let workshop = window
        .script("return location.origin;")
        .await
        .as_str()
        .expect("the window's page has an origin")
        .to_owned();

    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("loopback client");
    assert!(
        client
            .get(&workshop)
            .send()
            .await
            .expect("Workshop page")
            .status()
            .is_success()
    );
    let close = window.element(CLOSE_BUTTON).await;
    // Workshop may be gone before it can answer the click, so the answer
    // is not waited on as a success.
    let _ = window
        .command(&format!("element/{close}/click"), json!({}))
        .await;

    tokio::time::timeout(STEP, async {
        while client
            .get(&workshop)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok()
        {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .expect("Workshop stops serving its page once its window is closed");
}
