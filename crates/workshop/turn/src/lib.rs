//! One Workshop chat turn, driven by the caller's future.
//!
//! ## Invariants
//!
//! - Tier: feature. `workshop-tools` owns Plugin calls and file access.
//! - Each model round selects its broker and model, then renders that model's tools.
//! - Only a completed reply authorizes calls. A batch runs in reply order and
//!   enters history with all its results, even when a tool returns an error.
//! - On overflow, compaction preserves leading instructions and the latest two
//!   turns. The shorter history replaces the original on a successful retry.

use std::ops::Range;
use std::sync::Arc;

use runvil_host::client::Broker;
use runvil_types::{
    BlockContent, Error, ErrorCode, InferenceBroker, InferenceOptions, InferenceRequest,
    InferenceResponse, Message, MessageRole, ModelDescriptor, StreamDelta, StreamEventSink,
    ToolReply,
};
use workshop_tools::Tools;

const MAX_ROUNDS: usize = 32;
const MAX_CALLS: usize = 128;

/// Inline notifications in delivery order. Only completed replies authorize calls.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A fragment of the visible response.
    Text(String),
    /// A reasoning preview, separate from the visible response.
    Reasoning(String),
    /// The complete reply for this round, before dispatching its calls.
    Reply(Arc<InferenceResponse>),
    /// Untrusted progress for one call. Only the result enters history.
    ToolOutput {
        /// The request id in this round's reply.
        call_id: String,
        /// Plain text for the live display.
        text: String,
    },
    /// The result, including tool errors, to send to the model.
    ToolResult(ToolReply),
    /// The failed round's diagnostic before a private summary and retry.
    Compacting(String),
}

/// Submit one input. Select the current broker and request its tools for
/// each round. `emit` runs inline and should return promptly.
///
/// Dropping the future stops inference or dispatch. History retains the input
/// and completed exchanges. An unfinished batch never leaves orphan calls.
/// Stopping cannot undo effects of tools that have already run.
///
/// # Errors
/// Returns a selection, rendering, inference, compaction or limit failure.
/// Tool failures are results for the next round, not turn failures.
pub async fn turn(
    history: &mut Vec<Message>,
    input: &str,
    mut select: impl FnMut() -> Result<(Arc<Broker>, ModelDescriptor), String> + Send,
    tools: &Tools,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<String, String> {
    history.push(Message::user(input));
    let emit = Arc::new(emit);
    let preview = emit.clone();
    let sink: StreamEventSink = Arc::new(move |event| match event.into_delta() {
        Some(StreamDelta::Text(text)) => preview(Event::Text(text)),
        Some(StreamDelta::Reasoning(text)) => preview(Event::Reasoning(text)),
        None => {}
    });

    let mut remaining = MAX_CALLS;
    let mut compacted: Option<Vec<Message>> = None;
    for round in 1..=MAX_ROUNDS {
        let (broker, model) = select()?;
        let definitions = tools.render(&model).await?;
        let request = InferenceRequest::new(
            model.id().clone(),
            compacted.as_ref().unwrap_or(history).clone(),
            definitions,
            InferenceOptions::default(),
        )
        .map_err(|error| failed(&error))?;
        let reply = match broker.infer(request, Some(sink.clone())).await {
            Ok(reply) => Arc::new(reply),
            Err(error) => {
                let reason = failed(&error);
                if error.code != ErrorCode::ContextOverflow
                    || compacted.is_some()
                    || round == MAX_ROUNDS
                {
                    return Err(reason);
                }
                let Some(range) = older_turns(history) else {
                    return Err(reason);
                };
                emit(Event::Compacting(reason));
                let (broker, model) = select()?;
                compacted = Some(compact(history, range, &broker, model).await?);
                continue;
            }
        };

        let calls = reply.pending_calls();
        if round == MAX_ROUNDS && !calls.is_empty() {
            break;
        }
        if calls.len() > remaining {
            return Err("Model turn failed: tool call limit reached.".into());
        }
        remaining -= calls.len();
        emit(Event::Reply(Arc::clone(&reply)));
        let mut results = Vec::with_capacity(calls.len());
        for call in calls {
            let result = tools
                .call_with_output(&model, call, |text| {
                    emit(Event::ToolOutput {
                        call_id: call.id.clone(),
                        text: text.to_owned(),
                    });
                })
                .await;
            emit(Event::ToolResult(result.clone()));
            results.push(result);
        }
        let finished = results.is_empty();
        let exchange = reply.exchange(results).map_err(|error| failed(&error))?;
        // Commit the retry and its whole exchange together, with no await.
        if let Some(shorter) = compacted.take() {
            *history = shorter;
        }
        history.extend(exchange);
        if finished {
            return Ok(reply.visible_text());
        }
    }
    Err("Model turn failed: round limit reached.".into())
}

fn failed(error: &Error) -> String {
    format!("Model turn failed: {}", error.prose)
}

// Cut only at a user boundary, keeping the leading instructions and the last
// two turns, including all their assistant and tool messages.
fn older_turns(history: &[Message]) -> Option<Range<usize>> {
    let start = history.iter().position(|m| m.role != MessageRole::System)?;
    let (end, _) = history
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, m)| m.role == MessageRole::User)
        .nth(1)?;
    (start < end).then_some(start..end)
}

async fn compact(
    history: &[Message],
    range: Range<usize>,
    broker: &Broker,
    model: ModelDescriptor,
) -> Result<Vec<Message>, String> {
    let prompt = summary_prompt(&history[range.clone()]);
    let summary = broker
        .infer(InferenceRequest::prompt(model.id, prompt), None)
        .await
        .map_err(|error| failed(&error))?;
    let text = summary.visible_text();
    if text.trim().is_empty() || !summary.pending_calls().is_empty() {
        return Err("Model turn failed: expected a conversation summary.".into());
    }
    let mut shorter = history[..range.start].to_vec();
    shorter.push(Message::user(format!(
        "Summary of the earlier conversation: {text}"
    )));
    shorter.extend_from_slice(&history[range.end..]);
    Ok(shorter)
}

fn summary_prompt(older: &[Message]) -> String {
    const HEADER: &str = "Summarize this conversation:";
    const EXCERPT: usize = 1_500;
    let mut room = 48_000 - HEADER.len();
    let mut lines = Vec::new();
    for message in older.iter().rev() {
        let mut line = format!("\n{}: ", message.role);
        let limit = line.len() + EXCERPT;
        for block in &message.blocks {
            let part = match &block.kind {
                BlockContent::Text { text, .. } | BlockContent::Refusal { text } => text.as_str(),
                BlockContent::ToolCall(call) => call.name(),
                BlockContent::ToolReply(_) => message.content(),
                _ => continue,
            };
            let end = part.floor_char_boundary(limit - line.len());
            line.push_str(&part[..end]);
            if end < part.len() {
                break;
            }
        }
        if line.len() > room {
            break;
        }
        room -= line.len();
        lines.push(line);
    }
    let mut prompt = String::from(HEADER);
    prompt.extend(lines.into_iter().rev());
    prompt
}
