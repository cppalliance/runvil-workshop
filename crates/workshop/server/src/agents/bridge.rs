//! Temporary adapter from Workshop chat to the embedded Harness program.
//! The socket, conversation and transcript use only Workshop types.

use harness_client::TokioTimer;
use runvil::effect::Round;
use runvil::event::Event;
use runvil::harness::{
    Delta, FindTextPrompt, MemoryRecorder, Record, RunId, RunMeta, RunRecorder, StopAt,
};
use runvil::ids::{ChainId, TaskId};
use runvil::model::ModelId;
use runvil::{BoxFuture, Error, Harness, Host, RunSetup};
use tokio::sync::mpsc::UnboundedReceiver;
use workshop_agents::{ChatCommand, ChatEvent, Conversation, DeltaKind, FailureKind, ToolCall};

use super::{AgentSessions, run_vfs, selected_model};

const CHAT: &str = include_str!("../../../agents/agents/chat.md");

pub(super) async fn drive(
    sessions: &AgentSessions,
    chat: &Conversation,
    mut commands: UnboundedReceiver<ChatCommand>,
) -> Result<(), String> {
    let inner = &sessions.inner;
    inner.broker.chat_model_ready().await;
    let mut setup = RunSetup::new(
        Recorder {
            chat: chat.clone(),
            memory: MemoryRecorder::new(),
        },
        inner.broker.clone(),
        TokioTimer,
    )
    .has_user(true)
    .streaming(live_pieces(chat.clone()));
    if let Some(name) = selected_model(&inner.registry) {
        setup = setup.selected_model(ModelId::gateway(&name).map_err(|e| e.located_message())?);
    }
    let packs = inner.packs.registry().map_err(|e| e.located_message())?;
    let mounts = inner.mounts.clone();
    let harness = tokio::task::spawn_blocking(move || {
        let host = Host::builder(FindTextPrompt::new("chat", CHAT))
            .with_rust_plugin(move |registry| {
                *registry = packs;
                Ok(())
            })
            .build();
        let prompt = host.parse("chat")?;
        Ok::<_, Error>(Harness::new(host, prompt, setup.vfs(run_vfs(&mounts))))
    })
    .await
    .map_err(|e| format!("chat setup failed: {e}"))?
    .map_err(|e| e.located_message())?;

    let control = harness.control();
    let run = harness.run();
    tokio::pin!(run);
    let report = loop {
        tokio::select! {
            result = &mut run => break result.map_err(|e| e.located_message())?,
            command = commands.recv() => match command {
                Some(ChatCommand::Input(text)) => {
                    if !control.send(text) {
                        return Err("Chat ended before the message could be delivered.".to_owned());
                    }
                }
                Some(ChatCommand::Stop) => control.stop_round(),
                None => return Ok(()),
            }
        }
    };
    if let Err(error) = report.result {
        if error.is_canceled() {
            chat.report(FailureKind::Canceled, "Chat was canceled.".to_owned());
        } else {
            chat.report(FailureKind::RunFailed, error.located_message());
        }
    }
    Ok(())
}

fn live_pieces(chat: Conversation) -> impl Fn(Round, Delta) + Send + Sync + 'static {
    move |round, piece| {
        let (kind, content) = match piece {
            Delta::Text(text) => (DeltaKind::Text, text),
            Delta::Reasoning(text) => (DeltaKind::Reasoning, text),
        };
        chat.publish_delta(round.id.get(), kind, content);
    }
}

/// Filter before assigning indices. Internal task events never take a
/// position in the transcript a reconnecting client reads.
fn display(event: &Event) -> Option<ChatEvent> {
    let main = event.provenance().task == TaskId::from(ChainId::root());
    Some(match event {
        Event::InboxWaiting { .. } if main => ChatEvent::AwaitingInput,
        Event::InboxMessage { text, .. } if main => ChatEvent::UserMessage(text.clone()),
        Event::RunSucceeded { .. } if main => ChatEvent::Ended { failed: false },
        Event::RunFailed { .. } if main => ChatEvent::Ended { failed: true },
        Event::Thinking {
            turn,
            round,
            model,
            text,
            ..
        } => ChatEvent::Thought {
            turn: *turn,
            reply: round.get(),
            model: model.clone(),
            text: text.clone(),
        },
        Event::AssistantReply {
            turn,
            round,
            model,
            text,
            finish_reason,
            metrics,
            ..
        } => ChatEvent::Answer {
            turn: *turn,
            reply: round.get(),
            model: model.clone(),
            text: text.clone(),
            finish_reason: finish_reason.clone(),
            metrics: metrics
                .as_ref()
                .and_then(|metrics| serde_json::to_value(metrics).ok()),
        },
        Event::AssistantToolCalls {
            turn,
            round,
            model,
            calls,
            ..
        } => ChatEvent::ToolCalls {
            turn: *turn,
            reply: round.get(),
            model: model.clone(),
            calls: calls
                .iter()
                .map(|call| ToolCall {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                    tool: call.tool.as_ref().map(ToString::to_string),
                    vendor: call.vendor.clone(),
                })
                .collect(),
        },
        Event::ToolResult {
            turn,
            tool_call_id,
            content,
            ..
        } => ChatEvent::ToolResult {
            turn: *turn,
            tool_call_id: tool_call_id.clone(),
            content: content.clone(),
        },
        _ => return None,
    })
}

struct Recorder {
    chat: Conversation,
    memory: MemoryRecorder,
}

impl RunRecorder for Recorder {
    fn begin_run(&self, meta: RunMeta) -> BoxFuture<'_, Result<RunId, Error>> {
        self.memory.begin_run(meta)
    }

    fn append(&self, run: RunId, record: Record) -> BoxFuture<'_, Result<(), Error>> {
        self.memory.append(run, record)
    }

    fn append_event<'a>(
        &'a self,
        run: RunId,
        record: Record,
        event: &'a Event,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            self.memory.append_event(run, record, event).await?;
            match event {
                Event::ModelTurnFailed { .. } => {
                    self.chat
                        .report(FailureKind::ModelTurnFailed, "Model turn failed".to_owned());
                }
                Event::ToolCallFailed { .. } => {
                    self.chat
                        .report(FailureKind::ToolCallFailed, "Tool call failed".to_owned());
                }
                _ => {
                    if let Some(event) = display(event) {
                        self.chat.publish(event);
                    }
                }
            }
            Ok(())
        })
    }

    fn record_stop(&self, run: RunId, stop: StopAt) -> BoxFuture<'_, Result<(), Error>> {
        self.memory.record_stop(run, stop)
    }

    fn end_run(
        &self,
        run: RunId,
        result: Result<String, Error>,
    ) -> BoxFuture<'_, Result<(), Error>> {
        self.memory.end_run(run, result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runvil::event::ReplyOrigin;
    use runvil::ids::{Provenance, RoundId};
    use workshop_agents::Conversations;

    #[test]
    fn streaming_preserves_the_reply_id_and_preview_channel() {
        let chat = Conversations::new().open();
        let mut deltas = chat.subscribe_deltas();
        let sink = live_pieces(chat);
        let round = Round::new(RoundId::new(3), ReplyOrigin::Chat);
        sink(round, Delta::Text("one ".to_owned()));
        sink(round, Delta::Reasoning("hmm".to_owned()));

        for expected in [
            (DeltaKind::Text, "one ", 3),
            (DeltaKind::Reasoning, "hmm", 3),
        ] {
            let delta = deltas.try_recv().expect("piece published");
            assert_eq!((delta.kind, delta.content.as_str(), delta.reply), expected);
        }
        assert!(deltas.try_recv().is_err());
    }

    #[test]
    fn internal_events_and_child_inboxes_stay_out_of_chat() {
        let provenance = || Provenance::new(TaskId::from(ChainId::root().child(0)), 0);
        for event in [
            Event::SectionStarted {
                provenance: provenance(),
                section: String::new(),
            },
            Event::InboxWaiting {
                provenance: provenance(),
                section: String::new(),
            },
            Event::InboxMessage {
                provenance: provenance(),
                section: String::new(),
                text: "child".into(),
            },
            Event::RunSucceeded {
                provenance: provenance(),
                section: String::new(),
            },
            Event::RunFailed {
                provenance: provenance(),
                section: String::new(),
            },
        ] {
            assert_eq!(display(&event), None);
        }
    }
}
