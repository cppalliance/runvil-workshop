//! Non-baseline wire-shape pins and inbound parse refusals. Baseline
//! frame shapes are pinned against `tests/fixtures/workshop-frames.json`
//! in `workshop_frames.rs`.

use workshop_protocol::{
    Activity, ErrorEnvelope, ErrorFrame, InputResponse, SelectModelFrame, Severity,
    StatusBarUpdate, WorkbenchSnapshot,
};

/// Non-baseline `StatusBarUpdate` variants.
const STATUS_VARIANT_CASES: &[(&str, bool, Severity, Activity, &str, &str)] = {
    use Activity as A;
    use Severity as S;
    &[
        (
            "err_think",
            true,
            S::Error,
            A::Thinking,
            "error",
            "thinking",
        ),
        (
            "dbg_gen",
            false,
            S::Debug,
            A::Generating,
            "debug",
            "generating",
        ),
        ("info_think", true, S::Info, A::Thinking, "info", "thinking"),
        (
            "err_gen",
            false,
            S::Error,
            A::Generating,
            "error",
            "generating",
        ),
        ("dbg_busy", true, S::Debug, A::General, "debug", "general"),
    ]
};

/// Malformed inbound payloads: `(label, frame_kind, raw_json)`.
const INBOUND_REFUSAL_CASES: &[(&str, &str, &str)] = &[
    ("input_no_text", "input", r#"{"type":"input_response"}"#),
    (
        "input_int_text",
        "input",
        r#"{"type":"input_response","text":42}"#,
    ),
    ("select_no_model", "select", r#"{"type":"select_model"}"#),
    (
        "select_null",
        "select",
        r#"{"type":"select_model","model":null}"#,
    ),
    (
        "select_int",
        "select",
        r#"{"type":"select_model","model":7}"#,
    ),
];

#[test]
fn status_frame_variants_serialize_busy_severity_and_activity() {
    for &(label, busy, severity, activity, wire_severity, wire_activity) in STATUS_VARIANT_CASES {
        let update = StatusBarUpdate {
            label: label.to_string(),
            description: String::new(),
            busy,
            severity,
            activity,
        };
        let frame = serde_json::to_value(update.frame()).expect("status frame serializes");
        assert_eq!(frame["busy"], serde_json::json!(busy), "{label}: busy");
        assert!(frame.get("progress").is_none(), "{label}: no progress");
        assert_eq!(frame["severity"], wire_severity, "{label}: severity");
        assert_eq!(frame["activity"], wire_activity, "{label}: activity");
    }
}

#[test]
fn an_empty_workbench_explicitly_clears_the_selection() {
    let snapshot = WorkbenchSnapshot {
        selected_model: None,
        chat_ready: false,
    };
    assert_eq!(
        serde_json::to_value(snapshot.frame()).expect("workbench frame serializes"),
        serde_json::json!({"type": "workbench", "selected": null, "chat_ready": false})
    );
}

#[test]
fn inbound_frames_accept_valid_variants_and_refuse_malformed_payloads() {
    let gnarly = "line1\r\nline2 \"quoted\" {\"text\":\"decoy\"} \\slash 🦀";
    let response: InputResponse =
        serde_json::from_value(serde_json::json!({"type": "input_response", "text": gnarly}))
            .expect("input_response parses");
    assert_eq!(response.text, gnarly);

    let select: SelectModelFrame = serde_json::from_value(
        serde_json::json!({"type": "select_model", "model": "office/team/pick", "id": 4}),
    )
    .expect("a select_model request with an id parses");
    assert_eq!(select.model, "office/team/pick");

    for &(label, kind, raw) in INBOUND_REFUSAL_CASES {
        let refused = match kind {
            "input" => serde_json::from_str::<InputResponse>(raw).is_err(),
            "select" => serde_json::from_str::<SelectModelFrame>(raw).is_err(),
            _ => unreachable!("unknown kind {kind}"),
        };
        assert!(refused, "{label}: malformed payload must be refused");
    }
}

#[test]
fn error_frame_omits_absent_id_and_error_envelope_wraps_message_and_code() {
    let untagged = serde_json::to_value(ErrorFrame::new("unknown model".to_string(), None))
        .expect("untagged error frame serializes");
    assert_eq!(
        untagged,
        serde_json::json!({"type": "error", "message": "unknown model"})
    );

    let id = serde_json::json!(7);
    let tagged = serde_json::to_value(ErrorFrame::new("unknown model".to_string(), Some(&id)))
        .expect("tagged error frame serializes");
    assert_eq!(
        tagged,
        serde_json::json!({"type": "error", "message": "unknown model", "id": 7})
    );

    let envelope = ErrorEnvelope::new("file cannot be read", "read_file");
    assert_eq!(
        serde_json::to_value(&envelope).expect("envelope serializes"),
        serde_json::json!({"error": {"message": "file cannot be read", "code": "read_file"}})
    );
}
