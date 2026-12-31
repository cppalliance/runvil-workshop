//! Workshop server integration tests: boot, the workbench and chat sockets,
//! direct providers, native tools, desktop smoke tests and persistent state.

#[path = "../common/mod.rs"]
mod common;

mod agents;
mod boot;
mod chat_gate;
mod live;
// Starts the Workshop program on a display of its own, with tools only
// Linux has.
#[cfg(target_os = "linux")]
mod live_program;
// Drives the Workshop window through `tauri-driver`, on the same display.
#[cfg(target_os = "linux")]
mod live_window;
mod std_real_directory;
mod user_state;
mod workshop_socket;
mod workspace_shutdown;
mod workspace_timeout;
