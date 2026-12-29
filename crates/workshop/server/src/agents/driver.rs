//! A conversation owns its model history, mounted files and tool instances.
//! Socket attachments only observe it and enqueue commands.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use runvil_context::{Conversation as History, InferenceResponse};
use runvil_types::ToolReplyPart;
use tokio::sync::mpsc::UnboundedReceiver;
use workshop_agents::{ChatCommand, ChatEvent, Conversation, DeltaKind, FailureKind, ToolCall};
use workshop_tools::Tools;
use workshop_turn::Event;

use super::{AgentSessions, run_vfs, selected_model};
use crate::direct::Direct;

pub(super) async fn drive(
    sessions: &AgentSessions,
    chat: &Conversation,
    mut commands: UnboundedReceiver<ChatCommand>,
) -> Result<(), String> {
    let inner = &sessions.inner;
    let direct = inner
        .registry
        .state::<Direct>()
        .ok_or("Model service unavailable.")?;
    let search = Arc::clone(&direct);
    let plugins = inner.plugins.clone();
    let servers = inner.mcp_servers.clone();
    let mounts = inner.mounts.clone();
    let tools = tokio::task::spawn_blocking(move || {
        Tools::with_search(plugins.as_deref(), servers, run_vfs(&mounts), move || {
            search.web_search()
        })
    })
    .await
    .map_err(|_| "Could not prepare chat tools.")??;
    let mut history = History::default();
    let mut queued = VecDeque::new();
    let mut turn = 0_u32;
    let reply = Arc::new(AtomicU64::new(0));
    loop {
        let input = if let Some(input) = queued.pop_front() {
            input
        } else {
            chat.publish(ChatEvent::AwaitingInput);
            loop {
                match commands.recv().await {
                    Some(ChatCommand::Input(text)) => break text,
                    Some(ChatCommand::Stop) => {}
                    None => return Ok(()),
                }
            }
        };
        turn = turn.saturating_add(1);
        chat.publish(ChatEvent::UserMessage(input.clone()));
        let select = || {
            let slug = selected_model(&inner.registry)
                .or_else(|| direct.default_slug())
                .unwrap_or_default();
            let selection = direct.selected(&slug)?;
            // The broker invokes previews inline. Even a canceled request
            // consumes its own id, so a later reply cannot inherit its text.
            reply.fetch_add(1, Ordering::Relaxed);
            Ok(selection)
        };
        let sink = chat.clone();
        let id = Arc::clone(&reply);
        let run = workshop_turn::turn(&mut history, &input, select, &tools, move |event| {
            display(&sink, turn, id.load(Ordering::Relaxed), event);
        });
        tokio::pin!(run);
        loop {
            tokio::select! {
                result = &mut run => {
                    if let Err(message) = result {
                        chat.report(FailureKind::ModelTurnFailed, message);
                    }
                    break;
                }
                command = commands.recv() => match command {
                    Some(ChatCommand::Input(text)) => queued.push_back(text),
                    Some(ChatCommand::Stop) => break,
                    None => return Ok(()),
                }
            }
        }
    }
}

fn display(chat: &Conversation, turn: u32, reply: u64, event: Event) {
    match event {
        Event::Text(text) => chat.publish_delta(reply, DeltaKind::Text, text),
        Event::Reasoning(text) => chat.publish_delta(reply, DeltaKind::Reasoning, text),
        Event::Compacting(reason) => chat.report(FailureKind::ModelTurnFailed, reason),
        Event::Reply(response) => display_reply(chat, turn, reply, &response),
        Event::ToolOutput { call_id, text } => {
            chat.publish_delta(reply, DeltaKind::Tool(call_id), text);
        }
        Event::ToolResult(result) => {
            let content = result
                .content
                .into_iter()
                .map(|part| match part {
                    ToolReplyPart::Text { text } => text,
                    ToolReplyPart::Image(_) => "[image]".to_owned(),
                })
                .collect::<Vec<_>>()
                .join("\n");
            chat.publish(ChatEvent::ToolResult {
                turn,
                tool_call_id: result.call_id,
                content,
            });
        }
    }
}

fn display_reply(chat: &Conversation, turn: u32, reply: u64, response: &InferenceResponse) {
    let model = response.model().to_owned();
    if let Some(text) = response.reasoning_content() {
        chat.publish(ChatEvent::Thought {
            turn,
            reply,
            model: model.clone(),
            text,
        });
    }
    let calls = response.pending_calls();
    let text = response.visible_text();
    if calls.is_empty() || !text.is_empty() {
        chat.publish(ChatEvent::Answer {
            turn,
            reply,
            model: model.clone(),
            text,
            finish_reason: Some(response.stop_reason().as_str().to_owned()),
            metrics: response
                .metrics()
                .and_then(|m| serde_json::to_value(m).ok()),
        });
    }
    if !calls.is_empty() {
        let calls = calls
            .into_iter()
            .map(|call| ToolCall {
                id: call.id.clone(),
                name: call.name.clone(),
                arguments: serde_json::Value::Object(call.arguments.clone()),
                tool: None,
                vendor: None,
            })
            .collect();
        chat.publish(ChatEvent::ToolCalls {
            turn,
            reply,
            model,
            calls,
        });
    }
}
