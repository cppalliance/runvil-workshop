//! Start the actual Workshop program with an isolated home, daemon runtime
//! directory and loopback Runvil Gateway fixture.
//!
//! The one test here starts the program itself, on a display of its own
//! and a message bus of its own, so that no window opens on the person's
//! screen and the program cannot hand over to a Workshop the person has
//! open. It needs `setsid`, `xvfb-run`, `dbus-run-session` and `lsof`, so
//! it runs on Linux only. It is ignored unless asked for:
//!
//! ```text
//! RUNVIL_E2E_WORKSHOP_BIN=<path to rv-workshop> \
//!     cargo nextest run -p workshop-server -E 'test(live_program::)' --run-ignored ignored-only
//! ```

// clippy.toml's allow-expect-in-tests covers #[test] functions only, not
// the helpers they share; failing a test by panicking with the invariant
// named is exactly what these are for.
#![expect(
    clippy::expect_used,
    reason = "test helpers fail by panicking with the invariant named"
)]

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde_json::Value;

use crate::agents::{answer, collect_turn, delta_text};
use crate::common::PROVIDER_KEY;
use crate::live::{launch_chat, local_provider};

pub(crate) const STEP: Duration = Duration::from_secs(120);

/// A program this suite started, in a session of its own with every
/// process it starts. All of them are killed when the value is dropped.
pub(crate) struct OwnSession(Child);

impl OwnSession {
    /// The id of the session the program leads, which is its process id.
    fn session(&self) -> String {
        self.0.id().to_string()
    }

    /// The ids of the processes in the program's session.
    fn processes(&self) -> Vec<String> {
        let listed = Command::new("pgrep")
            .args(["-s", &self.session()])
            .output()
            .expect("pgrep runs");
        String::from_utf8_lossy(&listed.stdout)
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    }

    /// The loopback ports any of the program's processes listens on.
    fn loopback_ports(&self) -> Vec<u16> {
        let processes = self.processes();
        if processes.is_empty() {
            return Vec::new();
        }
        let listed = Command::new("lsof")
            .args(["-nP", "-a", "-p", &processes.join(",")])
            .args(["-iTCP", "-sTCP:LISTEN", "-Fn"])
            .output()
            .expect("lsof runs");
        String::from_utf8_lossy(&listed.stdout)
            .lines()
            .filter_map(|line| line.strip_prefix("n127.0.0.1:"))
            .filter_map(|port| port.parse().ok())
            .collect()
    }
}

impl Drop for OwnSession {
    fn drop(&mut self) {
        // The program runs under three wrappers, and its message bus
        // starts helpers of its own, so the whole session goes.
        let _ = Command::new("pkill")
            .args(["-KILL", "-s", &self.session()])
            .status();
        let _ = self.0.wait();
        // A killed process takes a moment to go. Waiting here means the
        // test leaves nothing running behind it.
        for _ in 0..50 {
            if self.processes().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Isolate the production daemon discovery and credential loader from the
/// desktop keyring, user files, and any live `runvil serve` on the machine.
pub(crate) fn own_session(folder: &Path, provider: &str, command: &[&str]) -> OwnSession {
    let run_dir = folder.join("run");
    let port = url::Url::parse(provider)
        .expect("gateway URL parses")
        .port()
        .expect("gateway URL has explicit port");
    runvil_host::daemon::write_daemon_file(
        &run_dir,
        &runvil_host::daemon::DaemonInfo {
            port,
            pid: std::process::id(),
            token: PROVIDER_KEY.to_owned(),
            version: "99.0.0".to_owned(),
            build_id: "fixture".to_owned(),
            started_at: "2026-12-31T00:00:00Z".to_owned(),
        },
    )
    .expect("daemon.json writes");
    let log = |name: &str| {
        Stdio::from(std::fs::File::create(folder.join(name)).expect("the log file creates"))
    };
    // `setsid` makes the child the leader of a new session, so the
    // session's id is the child's process id.
    let child = Command::new("setsid")
        .args(["dbus-run-session", "--", "xvfb-run", "-a"])
        .args(command)
        .env_clear()
        .env(
            "PATH",
            std::env::var_os("PATH").expect("test tool search path"),
        )
        .env("HOME", folder)
        .env("LANG", "C.UTF-8")
        .env("RUNVIL_RUN_DIR", &run_dir)
        .env(
            runvil_host::keys::CREDENTIALS_DIR_ENV,
            folder.join("credentials"),
        )
        .env("GDK_BACKEND", "x11")
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(log("stdout.log"))
        .stderr(log("stderr.log"))
        .spawn()
        .expect("the program starts");
    OwnSession(child)
}

/// A new folder for the Workshop program to start in. The program reads
/// the first `workshop.toml` it finds, beside itself and then in the
/// folder it starts in, and keeps its state beside that file.
pub(crate) fn settings_folder() -> tempfile::TempDir {
    let folder = tempfile::TempDir::new().expect("tempdir");
    std::fs::write(folder.path().join("workshop.toml"), "").expect("the settings file writes");
    folder
}

/// The Workshop program the environment names. A `workshop.toml` beside
/// the program would win over the one in [`settings_folder`], and the
/// tests would then run on that file's settings and keep their state
/// beside it. So a program with such a file is refused.
pub(crate) fn workshop_program() -> String {
    let program = std::env::var("RUNVIL_E2E_WORKSHOP_BIN")
        .expect("RUNVIL_E2E_WORKSHOP_BIN is the Workshop program to start");
    // Workshop looks beside the file a link leads to, so the link is
    // followed here too.
    let real = std::fs::canonicalize(&program).expect("the Workshop program exists");
    let beside = real.with_file_name("workshop.toml");
    assert!(
        !beside.exists(),
        "RUNVIL_E2E_WORKSHOP_BIN names a program with {} beside it, which Workshop reads before \
         the test's own settings; name a copy of the program in a folder of its own",
        beside.display()
    );
    real.to_string_lossy().into_owned()
}

/// The loopback port on which the program serves Workshop's page.
async fn served_port(workshop: &OwnSession, client: &reqwest::Client) -> u16 {
    tokio::time::timeout(STEP, async {
        loop {
            for port in workshop.loopback_ports() {
                let page = client
                    .get(format!("http://127.0.0.1:{port}/"))
                    .timeout(Duration::from_secs(2))
                    .send()
                    .await;
                if let Ok(page) = page
                    && let Ok(text) = page.text().await
                    && text.contains("<title>Runvil</title>")
                {
                    return port;
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    })
    .await
    .expect("the program serves Workshop's page on a loopback port within the deadline")
}

#[tokio::test]
#[ignore = "starts the desktop program under Xvfb; set RUNVIL_E2E_WORKSHOP_BIN"]
async fn the_workshop_program_discovers_a_direct_model_and_streams_a_reply() {
    let provider = local_provider().await;
    let folder = settings_folder();
    let workshop = own_session(folder.path(), &provider, &[&workshop_program()]);
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("loopback client");
    let port = served_port(&workshop, &client).await;
    let catalog = client
        .get(format!("http://127.0.0.1:{port}/v1/models"))
        .timeout(STEP)
        .send()
        .await
        .expect("Workshop answers discovery")
        .error_for_status()
        .expect("the provider accepts the fixture login")
        .json::<Value>()
        .await
        .expect("model catalog");
    assert_eq!(catalog["data"][0]["id"], "openai/smoke");
    assert!(!catalog.to_string().contains(PROVIDER_KEY));
    let (mut socket, _) = launch_chat(&format!("ws://127.0.0.1:{port}")).await;
    answer(&mut socket, "Say hello.").await;
    let turn = collect_turn(&mut socket).await;
    assert_eq!(delta_text(&turn), "echo:Say hello.");
    assert_eq!(
        turn.events.last().expect("reply")["event"]["content"],
        "echo:Say hello."
    );
    socket.close().await;
}
