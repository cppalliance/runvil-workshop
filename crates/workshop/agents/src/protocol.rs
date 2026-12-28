//! The conversation vocabulary the agent socket renders: ids, durable
//! transcript entries, and ephemeral deltas. Nothing here names the
//! socket's wire shape.

use std::fmt;

use rand::Rng as _;
use serde::{Deserialize, Serialize};

/// A conversation's unguessable id, minted by Workshop at launch. It is
/// also the name of the conversation's run. Conversations outlive socket
/// connections, so a client keeps the id to reattach after a disconnect.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConversationId(String);

impl ConversationId {
    /// Wraps an already-minted id.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// A fresh unguessable id: 128 bits from the OS-seeded cryptographic
    /// RNG, hex-encoded - wide enough that ids never collide across
    /// restarts, so a client's retained id never names a stranger's
    /// conversation.
    #[must_use]
    pub fn fresh() -> Self {
        let mut rng = rand::rng();
        Self(format!(
            "{:016x}{:016x}",
            rng.random::<u64>(),
            rng.random::<u64>()
        ))
    }

    /// The id `text` names, when it has the form [`fresh`](Self::fresh)
    /// mints.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        (text.len() == 32
            && text
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
        .then(|| Self(text.to_owned()))
    }

    /// The id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ConversationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Commands delivered in order to the chat driver. A stop affects the
/// current round, not queued messages or the conversation itself.
#[derive(Debug, PartialEq, Eq)]
pub enum ChatCommand {
    /// A user message, including one submitted during a turn.
    Input(String),
    /// Interrupt the current round.
    Stop,
}

/// A model-facing tool request as displayed in the chat transcript.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolCall {
    /// Provider-issued call id.
    pub id: String,
    /// Name the model called.
    pub name: String,
    /// Arguments the model supplied.
    pub arguments: serde_json::Value,
    /// Resolved tool identifier, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Pack vendor, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
}

/// Display events emitted by the chat driver. A model round's `reply`
/// matches its streaming previews and `turn` groups its calls and results.
#[derive(Debug, Clone, PartialEq)]
pub enum ChatEvent {
    /// Waiting for the next operator message.
    AwaitingInput,
    /// An accepted message as the driver consumes it.
    UserMessage(String),
    /// Completed reasoning for a model round.
    Thought {
        /// Turn number.
        turn: u32,
        /// Preview id.
        reply: u64,
        /// Serving model.
        model: String,
        /// Final reasoning text.
        text: String,
    },
    /// A completed model answer.
    Answer {
        /// Turn number.
        turn: u32,
        /// Preview id.
        reply: u64,
        /// Serving model.
        model: String,
        /// Final answer text.
        text: String,
        /// The provider's finish reason.
        finish_reason: Option<String>,
        /// Optional provider usage and timing data for the UI.
        metrics: Option<serde_json::Value>,
    },
    /// Final tool requests for this round.
    ToolCalls {
        /// Turn number.
        turn: u32,
        /// Preview id.
        reply: u64,
        /// Serving model.
        model: String,
        /// Requests in model order.
        calls: Vec<ToolCall>,
    },
    /// Result of one request.
    ToolResult {
        /// Turn number.
        turn: u32,
        /// Id of the request answered.
        tool_call_id: String,
        /// Answer as shown to the model.
        content: String,
    },
    /// Terminal event. A failure reports its own status.
    Ended {
        /// Whether the driver ended in error.
        failed: bool,
    },
}

impl ChatEvent {
    /// Which preview this event settles, if any.
    #[must_use]
    pub fn reply(&self) -> Option<u64> {
        match self {
            Self::Thought { reply, .. }
            | Self::Answer { reply, .. }
            | Self::ToolCalls { reply, .. } => Some(*reply),
            Self::AwaitingInput
            | Self::UserMessage(_)
            | Self::ToolResult { .. }
            | Self::Ended { .. } => None,
        }
    }
}

/// A chat event stamped once for both live and reconnecting readers.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionEvent {
    /// Position in this conversation's transcript, starting at zero.
    pub index: u64,
    /// Typed display payload.
    pub event: ChatEvent,
}

/// Which streaming side channel one delta belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum DeltaKind {
    /// Answer content, superseded by the round's reply event.
    Text,
    /// Reasoning content, superseded by the round's thinking event.
    Reasoning,
    /// Untrusted progress for the named call in this round.
    Tool(String),
}

/// One live streaming chunk of a model round.
///
/// Every delta is stamped with its round's id as `reply`, the id the
/// durable [`SessionEvent`] that supersedes it carries, so a client
/// coalesces chunks by that id and replaces them when the event arrives.
/// Deltas are ephemeral: they may drop under lag, and the completed-reply
/// event is the repair path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Delta {
    /// Which side channel the chunk belongs to.
    pub kind: DeltaKind,
    /// The chunk's text.
    pub content: String,
    /// The id of the round whose durable event will supersede this delta.
    pub reply: u64,
}
