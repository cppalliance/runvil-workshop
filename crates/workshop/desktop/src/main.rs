//! The `runvil-workshop` binary: the Runvil Workshop desktop app.
//!
//! Runs the workshop server in-process on a loopback listener with an
//! OS-assigned port and opens a Tauri window pointed at the listener's
//! URL. Window close and both quit gestures stop the server on app exit.
//!
//! ## Invariants
//!
//! - The webview loads only the in-process server's exact origin; every
//!   other http(s) target opens in the system browser.
//! - The `main` window's Tauri capability is granted to that exact bound
//!   origin, built at setup, and never to a wildcard port.

// Release builds are a GUI app: no console window when launched from the
// installer. Debug builds keep the console so the eprintln diagnostics show.
// The tradeoff: in release those diagnostics have nowhere to print, so a
// boot failure also shows its error chain in a dialog (`boot_and_open`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// The only unsafe module in the crate: the WebView2 COM surface that
// reads real OS paths out of dropped File objects and grants the microphone.
#[cfg(target_os = "windows")]
#[expect(unsafe_code, reason = "raw WebView2 COM has no safe wrapper")]
mod bridge;
mod config;
mod drops;
#[cfg(target_os = "linux")]
mod linux_media;
mod navigation;
mod plugin;
mod quit;
mod window_state;

use std::env;
use std::error::Error;
use std::ffi::OsStr;
use std::io;
#[cfg(unix)]
use std::os::unix::process::CommandExt as _;
use std::process::{self, ExitCode};
use std::sync::{Mutex, PoisonError};

use anyhow::Context as _;
#[cfg(target_os = "macos")]
use tauri::TitleBarStyle;
use tauri::ipc::CapabilityBuilder;
use tauri::{App, AppHandle, Manager as _, RunEvent, WebviewUrl, WebviewWindowBuilder, Wry};
#[cfg(not(target_os = "windows"))]
use tauri::{DragDropEvent, WindowEvent};
use tauri_plugin_dialog::{DialogExt as _, MessageDialogKind};
use tauri_plugin_opener::OpenerExt as _;
use tracing_subscriber::EnvFilter;
use url::Url;
use workshop_server_api::{
    Config, PluginListing, ServerHandle, Termination, list_plugin_dir, spawn,
};

use crate::navigation::Navigation;

const DEFAULT_LOG_FILTER: &str = "info";

/// The managed slot holding the server until the `RunEvent::Exit` handler
/// shuts it down. `shutdown` consumes the handle, so the slot hands it over
/// exactly once.
type ServerSlot = Mutex<Option<ServerHandle>>;

/// The permission set the workshop page holds. The grant itself is built
/// in setup with the exact bound port: the OS assigns the port at boot, so
/// no capability file can name the origin.
const WINDOW_PERMISSIONS: &[&str] = &[
    "core:default",
    "core:window:default",
    "core:window:allow-minimize",
    "core:window:allow-close",
    "core:window:allow-start-dragging",
    "core:window:allow-toggle-maximize",
    "core:webview:allow-set-webview-zoom",
    "core:event:default",
    "dialog:allow-open",
    "dialog:allow-save",
    "updater:default",
    "process:allow-restart",
    "allow-desktop-update-supported",
    "allow-desktop-relaunch",
    "allow-quit",
];

fn main() -> ExitCode {
    // `runvil-workshop --version`: print the version and exit, without
    // booting the server or opening a window. The release workflows smoke-test
    // the installed package with it. The release build is GUI-subsystem on
    // Windows, but a piped or inherited stdout still receives the line.
    if env::args_os().any(|arg| arg == "--version") {
        println!("runvil-workshop {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    // `runvil-workshop --plugins`: print each library Plugin this
    // installation loads, as its name and its version, and exit, without
    // booting the server or opening a window. A library that does not load
    // goes to stderr with the reason. Installed builds keep no log file
    // (terminal runs log to stderr via `RUST_LOG`), so this is how a person
    // sees why an agent has no file tools, no shell, or no web tools, and
    // the release workflows check the installed Plugins with it.
    if env::args_os().any(|arg| arg == "--plugins") {
        let directory = match config::load() {
            Ok(config) => config.agents.plugins,
            Err(error) => {
                eprintln!("{error:?}");
                return ExitCode::FAILURE;
            }
        };
        let Some(directory) = directory else {
            eprintln!("this installation names no Plugin directory");
            return ExitCode::FAILURE;
        };
        return match list_plugin_dir(&directory) {
            Ok(PluginListing { loaded, failed }) => {
                for line in loaded {
                    println!("{line}");
                }
                for line in failed {
                    eprintln!("{line}");
                }
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!(
                    "cannot read the Plugin directory {}: {error}",
                    directory.display()
                );
                ExitCode::FAILURE
            }
        };
    }

    let _ = tracing_subscriber::fmt()
        .with_env_filter(log_filter())
        .with_writer(io::stderr)
        .try_init();

    let builder = tauri::Builder::default()
        // Registered first so a second launch exits inside `build`, before
        // its own setup could spawn a second server for the same workspace.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            desktop_update_supported,
            desktop_relaunch,
            quit::quit
        ])
        .on_menu_event(quit::handle_menu_event)
        .setup(boot_and_open);
    // Off Windows, OS file drops arrive as Tauri's own drag-drop event and
    // are dispatched into the same runvil:file-drop grant flow. On
    // Windows the drag-drop handler is disabled (see boot_and_open) and drops
    // arrive over the WebView2 web-message bridge instead.
    #[cfg(not(target_os = "windows"))]
    let builder = builder.on_window_event(|window, event| {
        if let WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) = event
            && let Some(webview) = window.get_webview_window(window.label())
        {
            drops::dispatch_file_drop(&webview, paths);
        }
    });
    let app = match builder
        .build(tauri::generate_context!())
        .context("build the desktop application")
    {
        Ok(app) => app,
        Err(error) => {
            eprintln!("{error:?}");
            return ExitCode::FAILURE;
        }
    };
    app.run(|handle, event| {
        if let RunEvent::Exit = event
            && let Some(server) = handle
                .try_state::<ServerSlot>()
                .and_then(|slot| slot.lock().unwrap_or_else(PoisonError::into_inner).take())
        {
            stop_server(server);
        }
    });
    ExitCode::SUCCESS
}

fn update_supported(os: &str, appimage: Option<&OsStr>) -> bool {
    os != "linux" || appimage.is_some_and(|value| !value.is_empty())
}

fn appimage_relaunch_path<'a>(os: &str, appimage: Option<&'a OsStr>) -> Option<&'a OsStr> {
    (os == "linux")
        .then_some(appimage)
        .flatten()
        .filter(|value| !value.is_empty())
}

const APPIMAGE_RELAUNCH_SCRIPT: &str = r#"pid="$1"
app="$2"
shift 2
attempts=0
while kill -0 "$pid" 2>/dev/null; do
    if [ -r "/proc/$pid/stat" ]; then
        stat=""
        IFS= read -r stat < "/proc/$pid/stat" || break
        case "${stat##*) }" in
            Z*) break ;;
        esac
    fi
    attempts=$((attempts + 1))
    if [ "$attempts" -ge 600 ]; then
        exit 1
    fi
    sleep 0.1 || sleep 1
done
exec -- "$app" "$@""#;

fn appimage_relaunch_command<I, S>(pid: u32, appimage: &OsStr, args: I) -> process::Command
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(APPIMAGE_RELAUNCH_SCRIPT)
        .arg("runvil-relaunch")
        .arg(pid.to_string())
        .arg(appimage)
        .args(args)
        .stdin(process::Stdio::null())
        .stdout(process::Stdio::null())
        .stderr(process::Stdio::null());
    // An AppImage's AppRun starts with `#!/usr/bin/env bash` and
    // AppRun.wrapped points LD_LIBRARY_PATH at the running mount. Leaving it
    // set makes Ubuntu 26.04's `/usr/bin/env` load the old AppImage's older
    // libsystemd.so.0 before the new AppImage starts
    // (https://github.com/cppalliance/runvil-workshop/issues/36).
    // Clear it on the waiting shell so neither `/bin/sh` nor the exec'd
    // AppImage inherits the old mount's library path.
    command.env_remove("LD_LIBRARY_PATH");
    // Detach from the exiting process's group so signals aimed at that
    // group cannot kill the relaunch helper before it execs.
    #[cfg(unix)]
    command.process_group(0);
    command
}

fn parse_log_filter(value: Result<String, env::VarError>) -> EnvFilter {
    match value {
        Ok(value) => match EnvFilter::try_new(&value) {
            Ok(filter) => filter,
            Err(error) => {
                eprintln!(
                    "ignoring invalid {}={value:?}: {error}; falling back to {DEFAULT_LOG_FILTER}",
                    EnvFilter::DEFAULT_ENV
                );
                EnvFilter::new(DEFAULT_LOG_FILTER)
            }
        },
        Err(env::VarError::NotPresent) => EnvFilter::new(DEFAULT_LOG_FILTER),
        Err(env::VarError::NotUnicode(_)) => {
            eprintln!(
                "ignoring non-UTF-8 {}; falling back to {DEFAULT_LOG_FILTER}",
                EnvFilter::DEFAULT_ENV
            );
            EnvFilter::new(DEFAULT_LOG_FILTER)
        }
    }
}

fn log_filter() -> EnvFilter {
    parse_log_filter(env::var(EnvFilter::DEFAULT_ENV))
}

#[tauri::command]
fn desktop_update_supported() -> bool {
    update_supported(env::consts::OS, env::var_os("APPIMAGE").as_deref())
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "a Tauri command handler receives the app handle by value"
)]
fn desktop_relaunch(app: AppHandle<Wry>) -> Result<(), String> {
    if let Some(appimage) =
        appimage_relaunch_path(env::consts::OS, env::var_os("APPIMAGE").as_deref())
    {
        // Spawn a detached shell that waits for this PID to exit before
        // exec'ing the AppImage, so the new instance cannot collide with
        // `tauri-plugin-single-instance` or the server/state directory while
        // `RunEvent::Exit` drains.
        appimage_relaunch_command(process::id(), appimage, env::args_os().skip(1))
            .spawn()
            .map_err(|error| {
                format!(
                    "could not relaunch {}: {error}",
                    std::path::Path::new(appimage).display()
                )
            })?;
        app.exit(0);
        return Ok(());
    }
    app.restart();
}

/// `spawn` returns once the listener is bound and the workspace restored.
fn start_server(config: Config) -> anyhow::Result<(ServerHandle, Url)> {
    let server = spawn(config).context("start the in-process workshop server")?;
    match Url::parse(server.url()).context("parse the workshop URL") {
        Ok(url) => Ok((server, url)),
        Err(error) => {
            stop_server(server);
            Err(error)
        }
    }
}

fn stop_server(server: ServerHandle) {
    match server.shutdown() {
        Ok(Termination::Graceful) => {}
        Ok(termination) => {
            eprintln!("the workshop server was forced down past its drain window: {termination:?}");
        }
        Err(error) => {
            eprintln!("could not shut the workshop server down cleanly: {error:?}");
        }
    }
}

/// The setup hook boots the in-process server, installs the window's
/// exact-port capability and menu, and opens the window. A boot failure
/// prints its full error chain, shows it in an error dialog, and exits the
/// process directly once the dialog closes: a release build on Windows has
/// no console, and returning `Err` would surface as Tauri's "Failed to
/// setup app" panic, losing the chain and the failure exit code. The hook
/// returns while the dialog is up, because some platforms run dialogs on
/// the event loop.
fn boot_and_open(app: &mut App) -> Result<(), Box<dyn Error>> {
    let booted = config::load()
        .context("load the workshop configuration")
        .and_then(start_server);
    let (server, url) = match booted {
        Ok(booted) => booted,
        Err(error) => {
            eprintln!("{error:?}");
            #[expect(
                clippy::exit,
                reason = "an Err from the setup hook becomes Tauri's \"Failed to setup app\" panic, \
                          which loses the error chain and the failure exit code"
            )]
            app.dialog()
                .message(format!("{error:?}"))
                .title("Runvil could not start")
                .kind(MessageDialogKind::Error)
                .show(|_| process::exit(1));
            return Ok(());
        }
    };

    // The capability must exist before the window does: the
    // authority resolves a window's grants at creation.
    app.add_capability(window_capability(&url))?;
    app.manage(ServerSlot::new(Some(server)));
    quit::install_menu(app)?;

    // Creates the workshop window on `url`: hidden while built so the
    // window-state restore never flashes, undecorated on Windows where the
    // custom HTML title bar replaces the native frame, overlay-titled on
    // macOS where the native traffic lights float over the custom bar's left
    // edge (the bar hides its Windows-style control cluster there), decorated
    // on Linux, restored to the open workspace file's saved geometry, then
    // shown. The saver that writes geometry back into the file is installed
    // before the show, so the first layout pass is saved.
    let server_origin = url.origin();
    let opener = app.handle().clone();
    let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.clone()))
        .title("Runvil")
        .inner_size(1024.0, 768.0)
        .visible(false)
        .on_navigation(move |target| {
            match navigation::classify_navigation(&server_origin, target.as_str()) {
                Navigation::Allow => true,
                Navigation::OpenExternally => {
                    if let Err(error) = opener.opener().open_url(target.as_str(), None::<&str>) {
                        eprintln!("could not open {target} in the system browser: {error}");
                    }
                    false
                }
            }
        });
    // Tauri's drag-drop handler suppresses HTML5 drag events on Windows
    // (https://github.com/tauri-apps/tauri/issues/15138), so Windows keeps
    // the handler off and takes Explorer drops over the WebView2
    // web-message bridge instead (bridge.rs).
    #[cfg(target_os = "windows")]
    let builder = builder.disable_drag_drop_handler();
    // macOS gets VS Code's overlay treatment: the native traffic lights
    // float over the webview's top-left with no native title bar, and the
    // custom HTML bar hides its Windows-style control cluster
    // (window-chrome.ts) and insets its left region clear of the lights.
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(TitleBarStyle::Overlay)
        .hidden_title(true);
    let window = builder.build()?;
    // An attach failure only degrades Explorer drops and the mic grant,
    // never the app.
    #[cfg(target_os = "windows")]
    if let Err(error) = bridge::attach(&window, url.origin()) {
        eprintln!("could not attach the WebView2 drop and microphone handlers: {error}");
    }
    #[cfg(target_os = "linux")]
    if let Err(error) = linux_media::grant_media_permissions(&window, url.origin()) {
        eprintln!(
            "could not enable WebKitGTK media capture; the microphone is unavailable: {error}"
        );
    }
    // Decorations come off after construction, not at build time: the
    // Groupy-compatible title bar pattern proven by other Tauri apps.
    #[cfg(target_os = "windows")]
    window.set_decorations(false)?;
    // Restore geometry from the workspace file before showing the window.
    window_state::attach(&window, url);
    window.show()?;
    Ok(())
}

/// The `main` window's capability: the permission set granted to the
/// exact loopback origin the in-process server bound. Building it in
/// setup is what lets the bind stay an OS-assigned port - a capability
/// file could name only a wildcard port, which would hand the window's
/// Tauri API surface to any other loopback server on the machine.
fn window_capability(url: &Url) -> CapabilityBuilder {
    let builder = CapabilityBuilder::new("workshop-main")
        .local(false)
        .remote(url.origin().ascii_serialization())
        .window("main");
    WINDOW_PERMISSIONS
        .iter()
        .copied()
        .fold(builder, CapabilityBuilder::permission)
}

#[cfg(test)]
mod tests {
    use tauri::ipc::RuntimeCapability as _;
    use tauri::utils::acl::capability::CapabilityFile;

    use super::*;

    #[test]
    fn crate_is_named_workshop() {
        assert_eq!(env!("CARGO_PKG_NAME"), "workshop");
    }

    const UPDATE_SUPPORT_CASES: &[(&str, &str, Option<&str>, bool)] = &[
        ("linux no env", "linux", None, false),
        ("linux empty env", "linux", Some(""), false),
        (
            "linux appimage",
            "linux",
            Some("/tmp/Runvil.AppImage"),
            true,
        ),
        ("windows", "windows", None, true),
        ("macos", "macos", None, true),
    ];

    #[test]
    fn linux_updates_require_an_appimage_runtime() {
        for &(label, os, appimage, expected) in UPDATE_SUPPORT_CASES {
            assert_eq!(
                update_supported(os, appimage.map(OsStr::new)),
                expected,
                "{label}"
            );
        }
    }

    #[test]
    fn appimage_relaunch_runs_only_on_linux_and_clears_ld_library_path() {
        let appimage = OsStr::new("/tmp/My Runvil $(id).AppImage");
        let args = ["--flag", "value with spaces", "$(echo injected)"];
        assert_eq!(
            appimage_relaunch_path("linux", Some(appimage)),
            Some(appimage)
        );
        assert_eq!(appimage_relaunch_path("linux", Some(OsStr::new(""))), None);
        assert_eq!(appimage_relaunch_path("linux", None), None);
        assert_eq!(appimage_relaunch_path("windows", Some(appimage)), None);
        assert_eq!(appimage_relaunch_path("macos", Some(appimage)), None);

        let command = appimage_relaunch_command(4242, appimage, args);
        assert_eq!(command.get_program(), OsStr::new("/bin/sh"));
        let actual = command.get_args().collect::<Vec<_>>();
        let mut expected = vec![
            OsStr::new("-c"),
            OsStr::new(APPIMAGE_RELAUNCH_SCRIPT),
            OsStr::new("runvil-relaunch"),
            OsStr::new("4242"),
            appimage,
        ];
        expected.extend(args.into_iter().map(OsStr::new));
        assert_eq!(actual, expected);

        assert!(
            !APPIMAGE_RELAUNCH_SCRIPT.contains("4242"),
            "the PID is passed as a positional argument, never interpolated"
        );
        assert!(
            !APPIMAGE_RELAUNCH_SCRIPT.contains("Runvil"),
            "the AppImage path is passed as a positional argument, never interpolated"
        );
        assert!(
            !APPIMAGE_RELAUNCH_SCRIPT.contains("injected"),
            "the original argv is passed as positional arguments, never interpolated"
        );
        assert!(APPIMAGE_RELAUNCH_SCRIPT.contains(r#"while kill -0 "$pid" 2>/dev/null; do"#));
        let exit_idx = APPIMAGE_RELAUNCH_SCRIPT
            .find("exit 1")
            .expect("the wait loop exits on timeout");
        let exec_idx = APPIMAGE_RELAUNCH_SCRIPT
            .find(r#"exec -- "$app" "$@""#)
            .expect("the helper execs the AppImage after the PID exits");
        assert!(
            exit_idx < exec_idx,
            "timeout must exit without exec'ing the AppImage"
        );
        assert!(
            command
                .get_envs()
                .any(|(key, value)| { key == OsStr::new("LD_LIBRARY_PATH") && value.is_none() })
        );
    }

    #[test]
    fn the_window_capability_names_the_exact_bound_origin() {
        let url = Url::parse("http://127.0.0.1:49152/").expect("the URL parses");
        let CapabilityFile::Capability(capability) = window_capability(&url).build() else {
            panic!("the builder produces a single capability");
        };
        assert!(
            !capability.local,
            "the window loads no local content; the grant is remote-only"
        );
        let remote = capability.remote.expect("the remote origins are set");
        assert_eq!(
            remote.urls,
            vec!["http://127.0.0.1:49152".to_string()],
            "the grant names the exact bound origin - a wildcard port would hand \
             the Tauri API surface to any loopback server"
        );
        assert_eq!(capability.windows, vec!["main".to_string()]);
        let permissions = format!("{:?}", capability.permissions);
        for permission in WINDOW_PERMISSIONS {
            assert!(
                permissions.contains(permission),
                "the capability includes {permission}"
            );
        }
    }

    #[test]
    fn the_window_grants_both_native_pickers() {
        // Open Workspace from File... uses the open picker; Save Workspace
        // As... and Duplicate Workspace... use the save picker. A missing
        // grant fails silently in the webview as a canceled dialog.
        for permission in ["dialog:allow-open", "dialog:allow-save"] {
            assert!(
                WINDOW_PERMISSIONS.contains(&permission),
                "the page needs {permission} for its File menu pickers"
            );
        }
    }

    #[test]
    fn startup_returns_a_ready_workspace_on_the_bound_origin() {
        let state = tempfile::tempdir().expect("temporary state directory");
        let (server, url) = start_server(Config {
            server: workshop_server_api::ServerConfig {
                bind: "127.0.0.1:0".to_owned(),
                state_dir: state.path().to_owned(),
            },
            agents: workshop_server_api::AgentsConfig::default(),
        })
        .expect("start Workshop");
        assert_eq!(url.host_str(), Some("127.0.0.1"));
        assert!(url.port().is_some_and(|port| port != 0));
        tauri::async_runtime::block_on(async {
            let current = url.join("workspace/file/current").expect("workspace URL");
            let response = reqwest::Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .expect("HTTP client")
                .get(current)
                .send()
                .await
                .expect("read the open workspace");
            assert_eq!(response.status(), reqwest::StatusCode::OK);
        });
        assert_eq!(
            server.shutdown().expect("stop Workshop"),
            Termination::Graceful
        );
    }

    #[test]
    fn log_filter_uses_valid_directives_and_falls_back_on_missing_or_invalid_values() {
        assert_eq!(
            parse_log_filter(Err(env::VarError::NotPresent)).to_string(),
            DEFAULT_LOG_FILTER,
            "an unset RUST_LOG uses the default filter"
        );
        assert_eq!(
            parse_log_filter(Ok("debug,workshop=trace".to_owned())).to_string(),
            "workshop=trace,debug",
            "a valid RUST_LOG directive is parsed into the filter"
        );
        assert_eq!(
            parse_log_filter(Ok("workshop=[".to_owned())).to_string(),
            DEFAULT_LOG_FILTER,
            "an unparseable RUST_LOG directive falls back to the default"
        );
        assert_eq!(
            parse_log_filter(Err(env::VarError::NotUnicode(std::ffi::OsString::from(
                "not-utf8"
            ))))
            .to_string(),
            DEFAULT_LOG_FILTER,
            "a non-UTF-8 RUST_LOG value falls back to the default"
        );
    }
}
