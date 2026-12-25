//! Workshop server integration tests, one module per behavior area: the
//! `/ws` socket and its heartbeat-driven frames, the `/agents/ws` socket
//! and the built-in chat agent's gate, the realtime relay, the
//! heartbeat loop, boot composition, the user-state bucket, the std file
//! tools over a real directory, the workspace file across a graceful
//! shutdown, and the workspace save deadline through the full router.

#[path = "../common/mod.rs"]
mod common;

mod agents;
mod boot;
mod chat_gate;
mod heartbeat;
mod heartbeat_loop;
mod live;
// Starts the Workshop program on a display of its own, with tools only
// Linux has.
#[cfg(target_os = "linux")]
mod live_program;
// Kills the process group of a Gateway it starts, which only Unix has.
#[cfg(unix)]
mod live_stop;
// Drives the Workshop window through `tauri-driver`, on the same display.
#[cfg(target_os = "linux")]
mod live_window;
// mod realtime_relay;
mod std_real_directory;
mod user_state;
mod workshop_socket;
mod workspace_shutdown;
mod workspace_timeout;
