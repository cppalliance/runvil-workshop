//! Wire frames for Workshop chat. `launch` accepts only the fixed chat
//! target. The `agents` frame lists conversations in this server.
//! A reattachment starts at index zero. Live deltas share their `reply`
//! with the final answer, thought or tool request that replaces them.
//!
//! The TypeScript half of this contract is
//! `crates/workshop/ui/src/services/protocol.ts`; the two files
//! cross-cite each other so a shape change touches both or neither.
//! Every shape is pinned by this module's tests and by the shared fixture
//! `tests/fixtures/agent-frames.json`, asserted as the same JSON by the
//! SPA suite's `crates/workshop/ui/test/agent-wire-fixtures.mjs`, so drift
//! on either side fails that side's tests.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use workshop_agents::{ChatEvent, SessionEvent, ToolCall};

/// A session request the client sends: `launch`, `attach`, `resume`,
/// `cancel`, `close`, `discard`, or `list`.
/// Fields beyond the ones a variant names are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum SessionRequest {
    /// Start the built-in chat.
    Launch,
    /// `{"type":"attach","session":"..."}` reattaches to a running
    /// session.
    Attach {
        /// The id an earlier [`AgentSessionFrame`] named.
        session: String,
    },
    /// `{"type":"resume","session":"..."}` attaches to a listed conversation.
    Resume {
        /// The id a [`ResumableConversation`] named.
        session: String,
    },
    /// `{"type":"cancel"}` fires the attached session's turn-cancel.
    Cancel,
    /// `{"type":"close"}` releases the socket's hold on the attached
    /// conversation, retaining the transcript in this process.
    Close,
    /// `{"type":"discard","session":"..."}` deletes a conversation that no
    /// other socket holds.
    Discard {
        /// The id an [`AgentSessionFrame`] or a [`ResumableConversation`]
        /// named.
        session: String,
    },
    /// `{"type":"list"}` asks for the agents frame again.
    List,
}

/// Why an inbound frame is not a [`SessionRequest`]. Each variant renders
/// as the socket's refusal text, so serde's own error text never reaches
/// the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(super) enum RequestRefusal {
    /// A `launch` frame whose `agent` is absent or not a string.
    #[error("launch frame without an agent name")]
    LaunchWithoutAgent,
    /// A launch requested a different target.
    #[error("unknown agent; Workshop launches only chat")]
    NotChat,
    /// An `attach` frame whose `session` is absent or not a string.
    #[error("attach frame without a session id")]
    AttachWithoutSession,
    /// A `resume` frame whose `session` is absent or not a string.
    #[error("resume frame without a session id")]
    ResumeWithoutSession,
    /// A `discard` frame whose `session` is absent or not a string.
    #[error("discard frame without a session id")]
    DiscardWithoutSession,
    /// A frame whose `type` names no request. The socket routes
    /// `input_response` before parsing, so the text lists it too.
    #[error(
        "unknown frame type; expected \"launch\", \"attach\", \"resume\", \
         \"input_response\", \"cancel\", \"close\", \"discard\", or \"list\""
    )]
    UnknownType,
}

impl SessionRequest {
    /// Parses one inbound frame. Only a JSON object carries a `type`, so
    /// anything else is an unknown type.
    ///
    /// # Errors
    /// Returns the [`RequestRefusal`] naming what the frame lacks.
    pub(super) fn parse(frame: &Value) -> Result<Self, RequestRefusal> {
        let refusal = match frame.get("type").and_then(Value::as_str) {
            Some("launch") => {
                return match frame.get("agent").and_then(Value::as_str) {
                    Some("chat") => Ok(Self::Launch),
                    Some(_) => Err(RequestRefusal::NotChat),
                    None => Err(RequestRefusal::LaunchWithoutAgent),
                };
            }
            Some("attach") => RequestRefusal::AttachWithoutSession,
            Some("resume") => RequestRefusal::ResumeWithoutSession,
            Some("discard") => RequestRefusal::DiscardWithoutSession,
            Some("cancel" | "close" | "list") => RequestRefusal::UnknownType,
            _ => return Err(RequestRefusal::UnknownType),
        };
        Self::deserialize(frame).map_err(|_| refusal)
    }
}

/// The current chat list, newest first. Every push replaces the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct AgentsFrame {
    #[serde(rename = "type")]
    kind: &'static str,
    /// The running conversations with input, newest first.
    resumable: Vec<ResumableConversation>,
}

impl AgentsFrame {
    #[must_use]
    pub(super) fn new(resumable: Vec<ResumableConversation>) -> Self {
        Self {
            kind: "agents",
            resumable,
        }
    }
}

/// One conversation of [`AgentsFrame`]'s resumable list:
/// `{"session":"...","agent":"...","title":"..."}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct ResumableConversation {
    /// The conversation's id, which a `resume` frame names.
    session: String,
    /// Fixed display label retained for the UI.
    agent: &'static str,
    /// The first message the operator sent, cut to a bounded length.
    title: String,
}

impl ResumableConversation {
    #[must_use]
    pub(super) fn new(session: String, title: String) -> Self {
        Self {
            session,
            agent: "chat",
            title,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct DiscardedFrame {
    #[serde(rename = "type")]
    kind: &'static str,
    session: String,
}

impl DiscardedFrame {
    #[must_use]
    pub(super) fn new(session: String) -> Self {
        Self {
            kind: "discarded",
            session,
        }
    }
}

/// The answer to a refused `discard`:
/// `{"type":"discard_refused","session":"...","message":"...","released":false}`;
/// `released` is true when the discard stopped the socket's own
/// conversation before it was refused, so the socket no longer serves it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct DiscardRefusedFrame {
    #[serde(rename = "type")]
    kind: &'static str,
    session: String,
    message: String,
    released: bool,
}

impl DiscardRefusedFrame {
    #[must_use]
    pub(super) fn new(session: String, message: String, released: bool) -> Self {
        Self {
            kind: "discard_refused",
            session,
            message,
            released,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct SessionEndedFrame {
    #[serde(rename = "type")]
    kind: &'static str,
    session: String,
    message: String,
}

impl SessionEndedFrame {
    #[must_use]
    pub(super) fn new(session: String, message: String) -> Self {
        Self {
            kind: "session_ended",
            session,
            message,
        }
    }
}

/// The direct reply to a `launch` or `attach` frame:
/// `{"type":"agent_session","session":"...","agent":"..."}`. The client
/// keeps the session id to reattach after a disconnect - sessions
/// outlive sockets.
///
/// Delivery: durable - a direct per-request reply sent by the loop that
/// owns the socket, the contract's no-cursor case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct AgentSessionFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    /// The session's unguessable id.
    session: &'a str,
    /// Fixed display label.
    agent: &'static str,
}

impl<'a> AgentSessionFrame<'a> {
    /// Builds the acknowledgment for `session` running `agent`.
    #[must_use]
    pub(super) fn new(session: &'a str) -> Self {
        Self {
            kind: "agent_session",
            session,
            agent: "chat",
        }
    }
}

/// Labels consumed by the chat panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[non_exhaustive]
enum AgentEventKind {
    /// A completed assistant reply.
    #[serde(rename = "agent_message")]
    AssistantReply,
    /// A batch of tool calls the model requested.
    #[serde(rename = "tool_call")]
    AssistantToolCalls,
    /// The result of one dispatched tool call.
    #[serde(rename = "tool_call_update")]
    ToolResult,
    /// A completed block of model thinking.
    #[serde(rename = "agent_thought")]
    Thinking,
    /// Text the user supplied.
    #[serde(rename = "user_message")]
    UserInput,
    /// The agent waits on its empty inbox for the operator's next message.
    #[serde(rename = "awaiting_input")]
    AwaitingInput,
    /// The driver ended.
    #[serde(rename = "run_ended")]
    RunEnded,
}

/// The UI's stable display shape, projected from a typed chat event.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
struct AgentEvent<'a> {
    /// What kind of thing happened.
    kind: AgentEventKind,
    /// The built-in chat always uses the unnamed section.
    section: &'a str,
    /// The model-turn counter the event was reported under.
    turn: u32,
    /// The kind-specific untrusted payload.
    content: Cow<'a, str>,
    /// The model that produced the event, for model-attributed kinds.
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<&'a str>,
    /// The provider-issued tool-call id the event answers to, for tool
    /// results.
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<&'a str>,
    /// The provider's finish reason, when it sent one.
    #[serde(skip_serializing_if = "Option::is_none")]
    finish_reason: Option<&'a str>,
    /// Everything measured about the model call that produced the event.
    #[serde(skip_serializing_if = "Option::is_none")]
    metrics: Option<&'a Value>,
}

impl<'a> AgentEvent<'a> {
    fn from_event(event: &'a ChatEvent) -> Self {
        let base = |kind: AgentEventKind, turn: u32, content: Cow<'a, str>| AgentEvent {
            kind,
            section: "",
            turn,
            content,
            model: None,
            tool_call_id: None,
            finish_reason: None,
            metrics: None,
        };
        match event {
            ChatEvent::Thought {
                turn, model, text, ..
            } => Self {
                model: Some(model),
                ..base(AgentEventKind::Thinking, *turn, Cow::Borrowed(text))
            },
            ChatEvent::Answer {
                turn,
                text,
                finish_reason,
                model,
                metrics,
                ..
            } => Self {
                model: Some(model),
                finish_reason: finish_reason.as_deref(),
                metrics: metrics.as_ref(),
                ..base(AgentEventKind::AssistantReply, *turn, Cow::Borrowed(text))
            },
            ChatEvent::ToolCalls {
                turn, model, calls, ..
            } => Self {
                model: Some(model),
                ..base(
                    AgentEventKind::AssistantToolCalls,
                    *turn,
                    Cow::Owned(render_tool_calls(calls)),
                )
            },
            ChatEvent::UserMessage(text) => base(AgentEventKind::UserInput, 0, Cow::Borrowed(text)),
            ChatEvent::AwaitingInput => base(AgentEventKind::AwaitingInput, 0, Cow::Borrowed("")),
            ChatEvent::Ended { .. } => base(AgentEventKind::RunEnded, 0, Cow::Borrowed("")),
            ChatEvent::ToolResult {
                turn,
                tool_call_id,
                content,
            } => Self {
                tool_call_id: Some(tool_call_id),
                ..base(AgentEventKind::ToolResult, *turn, Cow::Borrowed(content))
            },
        }
    }
}

/// Renders a tool-call batch as the JSON array of its calls, so a reader
/// parses the ids, names, and arguments back out of one string field.
/// The calls hold only strings and JSON values, so serialization cannot
/// fail; the fallback keeps the projection total.
fn render_tool_calls(calls: &[ToolCall]) -> String {
    serde_json::to_string(calls).unwrap_or_else(|_| "[]".to_owned())
}

/// One durable entry of an agent session's event log:
/// `{"type":"agent_event","index":N,"event":{...}}` plus, on the
/// model-round content kinds (`agent_thought`, `agent_message`,
/// `tool_call`), the `reply` id that coalesces the round's ephemeral
/// deltas away (see [`AgentDeltaFrame`]).
///
/// Delivery: durable - `index` is the entry's position in the session's
/// event log, and the per-client cursor recovers everything past it on
/// reconnect.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(super) struct AgentEventFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    /// The entry's log index.
    index: u64,
    /// The reply id this event settles, present on the model-round
    /// content kinds and omitted elsewhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    reply: Option<u64>,
    /// The logged entry, in its wire shape.
    event: AgentEvent<'a>,
}

impl<'a> AgentEventFrame<'a> {
    #[must_use]
    pub(super) fn new(entry: &'a SessionEvent) -> Self {
        Self {
            kind: "agent_event",
            index: entry.index,
            reply: entry.event.reply(),
            event: AgentEvent::from_event(&entry.event),
        }
    }
}

/// Which streaming side channel one agent delta belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
#[non_exhaustive]
pub(super) enum AgentDeltaKind {
    /// Answer content, superseded by the round's `agent_message` event.
    Text,
    /// Reasoning content, superseded by the round's `agent_thought`
    /// event.
    Reasoning,
    /// Live progress, superseded by this call's result.
    Tool { tool_call_id: String },
}

/// One live streaming chunk of an agent's model round:
/// `{"type":"agent_delta","kind":"text","content":"...","reply":N}`.
///
/// Every delta is stamped with the `reply` id of its round, the id the
/// round's durable event carries, so the SPA coalesces chunks by that id
/// and replaces them when the event arrives (the ACP messageId
/// chunk-vs-upsert rule). A withdrawn round ends with no superseding
/// event: a message that lands while a round streams withdraws it, and
/// the reissued round streams under a new id, so the SPA drops the
/// withdrawn round's chunks at that `user_message`.
///
/// Delivery: ephemeral - deltas are sent on a bounded broadcast and may drop
/// under lag; the completed-reply event is the repair path, which is why
/// agent deltas never enter the event log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct AgentDeltaFrame {
    #[serde(rename = "type")]
    kind: &'static str,
    /// Which side channel the chunk belongs to.
    #[serde(flatten)]
    channel: AgentDeltaKind,
    /// The chunk's text.
    content: String,
    /// The id of the delta's round.
    reply: u64,
}

impl AgentDeltaFrame {
    /// Builds a delta frame holding `content` on `channel`, stamped with
    /// its round's `reply` id.
    #[must_use]
    pub(super) fn new(channel: AgentDeltaKind, content: String, reply: u64) -> Self {
        Self {
            kind: "agent_delta",
            channel,
            content,
            reply,
        }
    }
}

#[cfg(test)]
#[path = "wire-tests.rs"]
mod tests;
