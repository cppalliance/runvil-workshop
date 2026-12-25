//! Typed chat frame and transcript cursor tests.

use workshop_agents::{ChatEvent, Delta, SessionEvent};

use super::super::{advance, delta_frame};
use crate::agents::wire::{AgentDeltaFrame, AgentDeltaKind};

#[test]
fn delta_frames_map_conversation_channels_to_wire_shapes() {
    // The conversation's `Delta` is `#[non_exhaustive]`, so each
    // fixture is deserialized rather than written as a struct literal.
    let cases = [
        (
            r#"{"kind":"text","content":"po","reply":2}"#,
            Some(AgentDeltaFrame::new(
                AgentDeltaKind::Text,
                "po".to_owned(),
                2,
            )),
        ),
        (
            r#"{"kind":"reasoning","content":"hmm","reply":3}"#,
            Some(AgentDeltaFrame::new(
                AgentDeltaKind::Reasoning,
                "hmm".to_owned(),
                3,
            )),
        ),
    ];

    for (json, expected) in cases {
        let delta: Delta = serde_json::from_str(json).expect("the delta fixture parses");
        assert_eq!(delta_frame(delta), expected);
    }
}

fn message(index: u64) -> SessionEvent {
    SessionEvent {
        index,
        event: ChatEvent::UserMessage("ping".into()),
    }
}

#[test]
fn history_and_live_overlap_never_duplicates_or_skips_an_index() {
    let mut cursor = 0;
    assert_eq!(advance(&mut cursor, &message(1)), None);
    assert_eq!(cursor, 0, "a gap needs the missing history first");
    for index in 0..3 {
        let text = advance(&mut cursor, &message(index)).expect("next frame");
        let frame: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(frame["index"], index);
        assert_eq!(frame["event"]["kind"], "user_message");
        assert_eq!(advance(&mut cursor, &message(index)), None);
        assert_eq!(cursor, index + 1);
    }
}
