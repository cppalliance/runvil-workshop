//! Runvil Workshop HTTP server.
//!
//! [`Config::load`] reads local settings. [`AppState::new`] assembles
//! the services behind [`router`]. [`spawn`] runs them in-process on a
//! dedicated thread and starts gateway model discovery through `runvil serve`.
//!
//! The crate is the composition root of the workshop server
//! decomposition: the feature subsystems (`workshop-user-state`,
//! `workshop-workspace`, and the agent-sessions subsystem in `agents`,
//! which serves the `/agents/ws` agent-session socket and the
//! `/v1/models` catalog refresh, owns that socket's wire frames in
//! `agents::wire`, builds each conversation's run over `workshop-agents`,
//! the conversation layer, and keeps its history in memory), the `/ws` workshop socket in
//! `workshop_socket`, local dictation at `/v1/realtime` in `speech`, the
//! domain services (`workshop-status`,
//! `workshop-menu`, `workshop-tools`), and the vocabulary crates (`workshop-protocol`,
//! `workshop-registry`, `workshop-support`) are assembled in `app`,
//! where every subsystem self-registers its routes, state handles, and
//! push channels into the registry.
//!
//! ## Invariants
//!
//! - Tier: server; may depend on: the vocabulary crates
//!   (`workshop-protocol`, `workshop-registry`, `workshop-support`),
//!   the service crates (`workshop-menu`, `workshop-status`,
//!   `workshop-tools`), and the feature crates (`workshop-agents`,
//!   `workshop-turn`, `workshop-user-state`, `workshop-workspace`). Chat
//!   connects to the shared `runvil serve` daemon through `runvil-host` and
//!   loads the statically linked Plugins through `workshop-tools`.
//!   `cargo test -p build-xtask` enforces the tier and product
//!   boundaries. Read `crates/workshop-server/AGENTS.md` before adding an
//!   import.
//! - One task owns each socket: a single `select!` loop reads inbound
//!   frames and writes every outbound frame itself - no outbox channel,
//!   no writer task. Agent conversations are the documented carve-out:
//!   they outlive sockets on purpose.
//! - Status-bar reporting for a conversation is derived in the server
//!   from the conversation's events, deltas, and failure reports.
//! - Every API route sits behind `cross_site::guard`, which refuses
//!   cross-site requests and any `Host` that names a non-loopback
//!   authority; `/health` and the UI assets stay outside it.
//! - Socket handlers check the browser's `Origin` through `cross_site::origin_allowed`.
//!   Dictation also checks the exact Workshop origin before preparing `runvil-speech`.

mod agents;
mod app;
mod assets;
mod cross_site;
mod direct;
mod error;
mod prompts;
mod serve;
mod speech;
mod websocket;
mod workshop_socket;

/// Crate-internal test seams, re-exported to the integration-test binary.
/// These expose the status and picker buses and isolated provider fixtures.
#[cfg(any(test, feature = "test-fixtures"))]
#[doc(hidden)]
pub mod fixtures;

pub use agents::{PluginListing, list_plugins};
pub use app::{AppState, router};
pub use serve::{ServerHandle, SpawnError, Termination, spawn};
pub use workshop_support::{AgentsConfig, Config, MountConfig, ServerConfig};
