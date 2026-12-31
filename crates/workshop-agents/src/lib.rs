//! Workshop chat sessions. Each conversation owns its command queue,
//! indexed transcript, and live delta and error streams. The server
//! supplies the driver that consumes commands and publishes chat events.
//!
//! ## Invariants
//!
//! - Tier: feature; may depend on vocabulary and service crates only (and
//!   currently depends only on third-party crates). Chat controls and
//!   events are Workshop types. `cargo test -p build-xtask` enforces the
//!   tier and product boundaries.
//! - The transcript contains exactly the display events in order.
//!   Streaming previews and transient failures use separate broadcasts.
//! - Disconnecting a socket leaves the conversation available. Ending
//!   the driver removes it from the table and closes its broadcasts.

mod conversation;
mod protocol;
mod state;
mod table;
mod transcript;

pub use conversation::Conversation;
pub use protocol::{
    ChatCommand, ChatEvent, ConversationId, Delta, DeltaKind, SessionEvent, ToolCall,
};
pub use state::{FailureKind, SessionFailure, SessionState};
pub use table::Conversations;
