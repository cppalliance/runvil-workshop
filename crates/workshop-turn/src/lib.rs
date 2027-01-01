//! One Workshop chat turn, driven by the caller's future.
//!
//! ## Invariants
//!
//! - Tier: feature; may depend on vocabulary and service crates only.
//!   `workshop-tools` owns Plugin calls and file access, and
//!   `cargo test -p build-xtask` enforces the tier and product boundaries.
//! - Each model round selects its broker and model, then renders that model's tools.
//! - Only a completed reply authorizes calls. A batch runs in reply order and
//!   enters history with all its results, even when a tool returns an error.
//! - Compaction delegates planning, pruning, and summary prompts to
//!   `runvil-context`. The shorter history replaces the original on a
//!   successful retry.

use std::sync::Arc;

use runvil_context::{
    Compaction, ContextAdmission, Conversation, InferenceBroker, InferenceRequest,
    InferenceResponse, OverflowReason, Projection, Record, TokenBudget, UsageAnchor,
};
use runvil_types::{
    Error, ErrorCode, InferenceOptions, ModelDescriptor, StreamDelta, StreamEventSink, ToolReply,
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
pub async fn turn<B: InferenceBroker + ?Sized>(
    history: &mut Conversation,
    input: &str,
    mut select: impl FnMut() -> Result<(Arc<B>, ModelDescriptor), String> + Send,
    tools: &Tools,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<String, String> {
    history
        .push(Record::user(input))
        .map_err(|error| failed(&error))?;
    let emit = Arc::new(emit);
    let preview = emit.clone();
    let sink: StreamEventSink = Arc::new(move |event| match event.into_delta() {
        Some(StreamDelta::Text(text)) => preview(Event::Text(text)),
        Some(StreamDelta::Reasoning(text)) => preview(Event::Reasoning(text)),
        None => {}
    });

    let mut remaining = MAX_CALLS;
    let mut compacted: Option<Conversation> = None;
    let mut anchor: Option<UsageAnchor> = None;
    for round in 1..=MAX_ROUNDS {
        let (broker, model) = select()?;
        let definitions = tools.render(&model).await?;
        let budget = TokenBudget::new(&model, None);
        let active = compacted.as_ref().unwrap_or(history);
        let sent = active.project().map_err(|error| failed(&error))?;
        match sent.admission(model.id(), budget, anchor.as_ref()) {
            ContextAdmission::Soft if compacted.is_none() && round < MAX_ROUNDS => {
                // Soft admission still fits the model window, so skip optional
                // compaction when planning or summarizing fails.
                if let Ok(Some(shorter)) =
                    compact(active, &sent, sent.compact(budget), &*broker, &model).await
                {
                    compacted = Some(shorter);
                    continue;
                }
            }
            ContextAdmission::Fit | ContextAdmission::Soft => {}
            ContextAdmission::Hard => {
                let reason = format!("Model turn failed: {}", OverflowReason::Precheck);
                if compacted.is_some() || round == MAX_ROUNDS {
                    return Err(reason);
                }
                let plan = sent.compact(budget);
                if matches!(plan, Compaction::Unchanged) {
                    return Err(reason);
                }
                emit(Event::Compacting(reason.clone()));
                compacted = Some(
                    compact(active, &sent, plan, &*broker, &model)
                        .await?
                        .ok_or(reason)?,
                );
                continue;
            }
        }
        let request = InferenceRequest::new(
            model.id().clone(),
            sent.clone(),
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
                let plan = sent.compact(budget);
                if matches!(plan, Compaction::Unchanged) {
                    return Err(reason);
                }
                emit(Event::Compacting(reason.clone()));
                let (broker, model) = select()?;
                compacted = Some(
                    compact(active, &sent, plan, &*broker, &model)
                        .await?
                        .ok_or(reason)?,
                );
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
        // Commit the retry and its whole exchange together, with no await.
        if let Some(mut shorter) = compacted.take() {
            shorter
                .append_exchange(&reply, results)
                .map_err(|error| failed(&error))?;
            *history = shorter;
        } else {
            history
                .append_exchange(&reply, results)
                .map_err(|error| failed(&error))?;
        }
        anchor = sent.anchor(model.id(), &reply);
        if finished {
            return Ok(reply.visible_text());
        }
    }
    Err("Model turn failed: round limit reached.".into())
}

fn failed(error: &Error) -> String {
    format!("Model turn failed: {}", error.prose)
}

async fn compact<B: InferenceBroker + ?Sized>(
    source: &Conversation,
    sent: &Projection,
    plan: Compaction,
    broker: &B,
    model: &ModelDescriptor,
) -> Result<Option<Conversation>, String> {
    let rewrite = match plan {
        Compaction::Unchanged => return Ok(None),
        Compaction::Rewrite(rewrite) => rewrite,
        Compaction::Summarize(summary_plan) => {
            let summary = broker
                .infer(
                    InferenceRequest::prompt(model.id().clone(), summary_plan.prompt()),
                    None,
                )
                .await
                .map_err(|error| failed(&error))?;
            if !summary.pending_calls().is_empty() {
                return Err("Model turn failed: expected a conversation summary.".into());
            }
            summary_plan
                .finish(&summary.visible_text())
                .map_err(|_| "Model turn failed: expected a conversation summary.".to_owned())?
        }
    };
    let mut shorter = source.clone();
    shorter
        .apply(rewrite)
        .map_err(|_| "Model turn failed: conversation changed during compaction.".to_owned())?;
    let projected = shorter.project().map_err(|error| failed(&error))?;
    Ok((projected.estimate_tokens() < sent.estimate_tokens()).then_some(shorter))
}
