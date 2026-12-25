//! Transcript indices and round stamps belong to Workshop.

use super::*;

#[test]
fn each_event_has_one_index_and_only_model_events_settle_previews() {
    let transcript = Transcript::new();
    let cases = [
        (ChatEvent::AwaitingInput, None),
        (ChatEvent::UserMessage("ping".into()), None),
        (
            ChatEvent::Thought {
                turn: 1,
                reply: 3,
                model: "m".into(),
                text: "thinking".into(),
            },
            Some(3),
        ),
        (
            ChatEvent::ToolCalls {
                turn: 1,
                reply: 3,
                model: "m".into(),
                calls: vec![],
            },
            Some(3),
        ),
        (
            ChatEvent::ToolResult {
                turn: 1,
                tool_call_id: "id".into(),
                content: "done".into(),
            },
            None,
        ),
        (
            ChatEvent::Answer {
                turn: 2,
                reply: 4,
                model: "m".into(),
                text: "OK".into(),
                finish_reason: None,
                metrics: None,
            },
            Some(4),
        ),
        (ChatEvent::Ended { failed: false }, None),
    ];
    let mut sent = Vec::new();
    for (index, (event, stamp)) in cases.into_iter().enumerate() {
        transcript.push(event, |entry| {
            assert_eq!(entry.index, index as u64);
            assert_eq!(entry.event.reply(), stamp);
            sent.push(entry.clone());
        });
    }
    assert_eq!(transcript.since(0), sent);
    assert_eq!(transcript.since(2), sent[2..]);
    assert!(transcript.since(u64::MAX).is_empty());
}
