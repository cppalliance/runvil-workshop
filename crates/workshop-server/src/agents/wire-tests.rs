//! Wire-shape pins for the agent-session frames and shared SPA fixture parity.

use std::path::Path;

use serde_json::{Value, json};
use workshop_protocol::InputResponse;

use super::*;

fn agent_fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/agent-frames.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("the fixture {} is readable: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("the fixture is valid JSON: {error}"))
}

fn wire(frame: &impl Serialize) -> Value {
    serde_json::to_value(frame).expect("the frame serializes")
}

fn event_frame(index: u64, event: ChatEvent) -> Value {
    wire(&AgentEventFrame::new(&SessionEvent { index, event }))
}

fn answer(reply: u64, text: &str, finish: Option<&str>, metrics: Option<Value>) -> ChatEvent {
    ChatEvent::Answer {
        turn: 2,
        reply,
        model: "llama-3".into(),
        text: text.to_owned(),
        finish_reason: finish.map(str::to_owned),
        metrics,
    }
}

#[test]
fn agent_event_projections_match_wire_contract() {
    let cases = [
        (
            ChatEvent::UserMessage("two words".into()),
            None,
            json!({"kind": "user_message", "section": "", "turn": 0, "content": "two words"}),
        ),
        (
            ChatEvent::AwaitingInput,
            None,
            json!({"kind": "awaiting_input", "section": "", "turn": 0, "content": ""}),
        ),
        (
            ChatEvent::Ended { failed: true },
            None,
            json!({"kind": "run_ended", "section": "", "turn": 0, "content": ""}),
        ),
        (
            answer(3, "bare", None, None),
            Some(3),
            json!({"kind": "agent_message", "section": "", "turn": 2, "content": "bare", "model": "llama-3"}),
        ),
        (
            answer(4, "cut", Some("length"), None),
            Some(4),
            json!({"kind": "agent_message", "section": "", "turn": 2, "content": "cut", "model": "llama-3", "finish_reason": "length"}),
        ),
        (
            ChatEvent::ToolCalls {
                turn: 1,
                reply: 0,
                model: "llama-3".into(),
                calls: vec![ToolCall {
                    id: "call_1".into(),
                    name: "read_file".into(),
                    arguments: json!({"path":"notes.txt"}),
                    tool: None,
                    vendor: None,
                }],
            },
            Some(0),
            json!({"kind":"tool_call","section":"","turn":1,"model":"llama-3",
                "content": r#"[{"id":"call_1","name":"read_file","arguments":{"path":"notes.txt"}}]"#}),
        ),
        (
            ChatEvent::Thought {
                turn: 2,
                reply: 2,
                model: "llama-3".into(),
                text: "thinking".into(),
            },
            Some(2),
            json!({"kind":"agent_thought","section":"","turn":2,"model":"llama-3","content":"thinking"}),
        ),
        (
            ChatEvent::ToolResult {
                turn: 2,
                tool_call_id: "call_7".into(),
                content: "data".into(),
            },
            None,
            json!({"kind":"tool_call_update","section":"","turn":2,"tool_call_id":"call_7","content":"data"}),
        ),
    ];
    for (event, reply, body) in cases {
        let mut expected = json!({"type":"agent_event", "index":3, "event":body});
        if let Some(reply) = reply {
            expected["reply"] = json!(reply);
        }
        assert_eq!(event_frame(3, event), expected);
    }
}

#[test]
fn each_request_frame_parses_into_its_variant() {
    let cases = [
        (
            "launch",
            json!({"type": "launch", "agent": "chat"}),
            SessionRequest::Launch,
        ),
        (
            "attach",
            json!({"type": "attach", "session": "a1b2"}),
            SessionRequest::Attach {
                session: "a1b2".to_owned(),
            },
        ),
        (
            "resume",
            json!({"type": "resume", "session": "c3d4"}),
            SessionRequest::Resume {
                session: "c3d4".to_owned(),
            },
        ),
        (
            "cancel_bare",
            json!({"type": "cancel"}),
            SessionRequest::Cancel,
        ),
        (
            "cancel_with_id",
            json!({"type": "cancel", "id": 4}),
            SessionRequest::Cancel,
        ),
        ("close", json!({"type": "close"}), SessionRequest::Close),
        (
            "discard",
            json!({"type": "discard", "session": "c3d4"}),
            SessionRequest::Discard {
                session: "c3d4".to_owned(),
            },
        ),
        ("list", json!({"type": "list"}), SessionRequest::List),
    ];
    for (label, frame, expected) in cases {
        assert_eq!(
            SessionRequest::parse(&frame),
            Ok(expected),
            "{label}: {frame}"
        );
    }
}

#[test]
fn malformed_request_frames_are_refused_with_the_socket_messages() {
    const UNKNOWN: &str = "unknown frame type; expected \"launch\", \"attach\", \"resume\", \
                           \"input_response\", \"cancel\", \"close\", \"discard\", or \"list\"";
    const CASES: &[(&str, &str, &str)] = &[
        (
            "launch-custom-agent",
            r#"{"type":"launch","agent":"other"}"#,
            "unknown agent; Workshop launches only chat",
        ),
        (
            "launch-missing-agent",
            r#"{"type":"launch"}"#,
            "launch frame without an agent name",
        ),
        (
            "launch-numeric-agent",
            r#"{"type":"launch","agent":7}"#,
            "launch frame without an agent name",
        ),
        (
            "attach-missing-session",
            r#"{"type":"attach"}"#,
            "attach frame without a session id",
        ),
        (
            "attach-null-session",
            r#"{"type":"attach","session":null}"#,
            "attach frame without a session id",
        ),
        (
            "resume-missing-session",
            r#"{"type":"resume"}"#,
            "resume frame without a session id",
        ),
        (
            "discard-numeric-session",
            r#"{"type":"discard","session":7}"#,
            "discard frame without a session id",
        ),
        ("unknown-type", r#"{"type":"mystery"}"#, UNKNOWN),
        ("missing-type", r#"{"agent":"chat"}"#, UNKNOWN),
        ("numeric-type", r#"{"type":7}"#, UNKNOWN),
        ("array-frame", r#"["cancel"]"#, UNKNOWN),
        ("string-frame", r#""cancel""#, UNKNOWN),
    ];
    for &(label, raw, expected) in CASES {
        let frame: Value =
            serde_json::from_str(raw).unwrap_or_else(|e| panic!("{label}: valid JSON: {e}"));
        let Err(refusal) = SessionRequest::parse(&frame) else {
            panic!("{label}: {frame} must be refused");
        };
        assert_eq!(refusal.to_string(), expected, "{label}: {frame}");
    }
}

#[test]
fn the_shared_fixture_pins_exactly_the_agreed_case_list() {
    let fixture = agent_fixture();
    let mut cases: Vec<&str> = fixture
        .as_object()
        .expect("the fixture is one object keyed by case name")
        .keys()
        .map(String::as_str)
        .collect();
    cases.sort_unstable();
    assert_eq!(
        cases,
        [
            "agent_delta_reasoning",
            "agent_delta_text",
            "agent_delta_tool",
            "agent_event_awaiting",
            "agent_event_minimal",
            "agent_event_run_ended",
            "agent_event_stamped",
            "agent_session",
            "agents",
            "attach",
            "cancel",
            "close",
            "discard",
            "discard_refused",
            "discarded",
            "input_response",
            "launch",
            "list",
            "resume",
            "session_ended",
        ],
        "both suites pin exactly the same case list, so a case added on one side fails the other"
    );
}

#[test]
fn server_to_client_agent_frames_match_the_shared_fixture() {
    let fixture = agent_fixture();
    assert_eq!(
        wire(&AgentsFrame::new(vec![ResumableConversation::new(
            "c3d4".to_owned(),
            "What do the notes say?".to_owned(),
        )])),
        fixture["agents"]
    );
    assert_eq!(
        wire(&AgentSessionFrame::new("a1b2")),
        fixture["agent_session"]
    );
    let discarded = DiscardedFrame::new("c3d4".to_owned());
    assert_eq!(wire(&discarded), fixture["discarded"]);
    let refused = DiscardRefusedFrame::new(
        "c3d4".to_owned(),
        "the conversation is open in a chat tab; close that tab to delete it".to_owned(),
        false,
    );
    assert_eq!(wire(&refused), fixture["discard_refused"]);
    let ended = SessionEndedFrame::new("c3d4".to_owned(), "chat setup failed".to_owned());
    assert_eq!(wire(&ended), fixture["session_ended"]);
    assert_eq!(
        event_frame(3, ChatEvent::UserMessage("hi".into())),
        fixture["agent_event_minimal"]
    );
    assert_eq!(
        event_frame(2, ChatEvent::AwaitingInput),
        fixture["agent_event_awaiting"]
    );
    assert_eq!(
        event_frame(5, ChatEvent::Ended { failed: false }),
        fixture["agent_event_run_ended"]
    );
    assert_eq!(
        event_frame(
            4,
            answer(
                1,
                "hello",
                Some("stop"),
                Some(fixture["agent_event_stamped"]["event"]["metrics"].clone())
            )
        ),
        fixture["agent_event_stamped"],
        "the event serializes in its wire shape, metrics and all"
    );
    assert_eq!(
        wire(&AgentDeltaFrame::new(
            AgentDeltaKind::Text,
            "po".to_owned(),
            2
        )),
        fixture["agent_delta_text"]
    );
    assert_eq!(
        wire(&AgentDeltaFrame::new(
            AgentDeltaKind::Reasoning,
            "hmm".to_owned(),
            2
        )),
        fixture["agent_delta_reasoning"]
    );
    assert_eq!(
        wire(&AgentDeltaFrame::new(
            AgentDeltaKind::Tool {
                tool_call_id: "call_0".into()
            },
            "32 files searched\n".into(),
            2
        )),
        fixture["agent_delta_tool"]
    );
}

#[test]
fn client_to_server_agent_frames_match_the_shared_fixture() {
    let fixture = agent_fixture();
    let response: InputResponse = serde_json::from_value(fixture["input_response"].clone())
        .expect("the fixture input_response parses");
    assert_eq!(response.text, "two words");
    assert_eq!(
        SessionRequest::parse(&fixture["launch"]),
        Ok(SessionRequest::Launch)
    );
    assert_eq!(
        SessionRequest::parse(&fixture["attach"]),
        Ok(SessionRequest::Attach {
            session: "a1b2".to_owned()
        })
    );
    assert_eq!(
        SessionRequest::parse(&fixture["resume"]),
        Ok(SessionRequest::Resume {
            session: "c3d4".to_owned()
        })
    );
    assert_eq!(
        SessionRequest::parse(&fixture["cancel"]),
        Ok(SessionRequest::Cancel)
    );
    assert_eq!(
        SessionRequest::parse(&fixture["close"]),
        Ok(SessionRequest::Close)
    );
    assert_eq!(
        SessionRequest::parse(&fixture["discard"]),
        Ok(SessionRequest::Discard {
            session: "c3d4".to_owned()
        })
    );
    assert_eq!(
        SessionRequest::parse(&fixture["list"]),
        Ok(SessionRequest::List)
    );
}
