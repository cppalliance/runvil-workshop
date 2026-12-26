use std::sync::{Arc, Mutex};

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use runvil_types::{Message, MessageRole};
use serde_json::{Value, json};
use tokio::time::timeout;
use workshop_turn::{Event, turn};

use super::support::{DEADLINE, Fixture, calls, echo, last, sse};

const SUMMARY: &str = "Summary of the earlier conversation: summary";
const PROMPT: &str = "Summarize this conversation:";

fn overflow() -> Response {
    let error = json!({"error":{
        "code":"context_length_exceeded",
        "message":"This request exceeds the model's maximum context length."
    }});
    (StatusCode::BAD_REQUEST, Json(error)).into_response()
}

fn summarize_or_refuse(request: &Value) -> Response {
    if last(request).starts_with(PROMPT) {
        sse(&[json!({"content":"summary"})], "stop")
    } else {
        overflow()
    }
}

#[tokio::test]
async fn consecutive_overflows_preserve_system_and_two_latest_turns() {
    let server = Fixture::serve(false, |req| {
        let count = req["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] != "system")
            .count();
        if count > 4 || last(req).starts_with(PROMPT) {
            summarize_or_refuse(req)
        } else {
            echo(req)
        }
    })
    .await;
    let model = server.model("chat");
    let mut history = vec![Message::system("instructions")];
    let long = "é".repeat(50_000);
    let events = Arc::new(Mutex::new(Vec::new()));
    for input in [long.as_str(), "second", "third", "fourth"] {
        let observed = events.clone();
        let answer = turn(
            &mut history,
            input,
            || Ok(model.clone()),
            &server.tools,
            move |event| observed.lock().unwrap().push(event),
        )
        .await
        .unwrap();
        assert_eq!(answer, format!("echo:{input}"));
    }
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 8);
    for (index, prior, current) in [(3, "second", "third"), (6, "third", "fourth")] {
        let summary = &requests[index];
        assert_eq!(summary["messages"].as_array().unwrap().len(), 1);
        let prompt = last(summary);
        assert!(prompt.starts_with(PROMPT));
        assert!(prompt.len() < 4_000);
        assert!(!prompt.contains("instructions") && !prompt.contains(prior));
        let retry = &requests[index + 1]["messages"];
        assert_eq!(retry[0]["content"], "instructions");
        assert_eq!(retry[1]["role"], "user");
        assert_eq!(retry[1]["content"], format!("{SUMMARY}\n\n{prior}"));
        assert_eq!(retry[2]["content"], format!("echo:{prior}"));
        assert_eq!(retry[3]["content"], current);
    }
    assert!(last(&requests[3]).contains("éé"));
    assert!(last(&requests[6]).contains(SUMMARY));
    assert_eq!(history.len(), 6);
    assert_eq!(history[1], Message::user(SUMMARY));
    assert_eq!(history[2], Message::user("third"));
    assert_eq!(history[5].visible_text(), "echo:fourth");
    let events = events.lock().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::Compacting(msg) if msg.contains("Model turn failed")))
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::Reply(reply) if reply.pending_calls().is_empty()))
            .count(),
        4
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::Text(text) if text == "summary"))
    );
}

#[tokio::test]
async fn overflow_retry_is_bounded_and_failure_keeps_the_original_turns() {
    let server = Fixture::serve(false, summarize_or_refuse).await;
    let model = server.model("chat");
    let mut history = Vec::new();
    for n in 0..20 {
        history.push(Message::user(format!("prompt{n} {}", "📌".repeat(500))));
        history.push(Message::assistant("x".repeat(2_000)));
    }
    let mut expected = history.clone();
    expected.push(Message::user("latest"));
    let failure = turn(
        &mut history,
        "latest",
        || Ok(model.clone()),
        &server.tools,
        |_| {},
    )
    .await
    .unwrap_err();
    assert!(failure.starts_with("Model turn failed"));
    assert_eq!(history, expected);
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    let prompt = last(&requests[1]);
    assert!(prompt.starts_with(PROMPT) && prompt.len() <= 48_000);
    assert!(prompt.contains("prompt18") && !prompt.contains("prompt0 "));
}

#[tokio::test]
async fn an_overflow_with_nothing_older_to_summarize_fails_immediately() {
    let server = Fixture::serve(false, |_| overflow()).await;
    let mut history = vec![Message::user("first"), Message::assistant("reply")];
    let result = turn(
        &mut history,
        "second",
        || Ok(server.model("chat")),
        &server.tools,
        |_| panic!("unexpected event"),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(server.requests.lock().unwrap().len(), 1);
    assert_eq!(history[2], Message::user("second"));
}

#[tokio::test]
async fn repeated_tool_errors_return_to_the_model_until_the_round_limit() {
    let server = Fixture::serve(false, |_| calls("two")).await;
    let mut history = Vec::new();
    // A fresh loopback broker per request keeps the default one-second pacing
    // interval out of this test of the turn's own bound.
    let run = turn(
        &mut history,
        "loop",
        || Ok(server.model("chat")),
        &server.tools,
        |event| {
            if let Event::ToolResult(result) = event {
                assert!(result.is_error);
            }
        },
    );
    let failure = timeout(DEADLINE, run).await.unwrap().unwrap_err();
    assert!(failure.contains("round limit"));
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 32);
    assert!(last(&requests[1]).contains("Unknown tool"));
    assert_eq!(history.len(), 1 + 31 * 3);
    assert_eq!(history.last().unwrap().role, MessageRole::Tool);
}

#[tokio::test]
async fn over_budget_batch_is_rejected_before_any_dispatch() {
    let server = Fixture::serve(true, |_| {
        let batch: Vec<_> = (0..129)
            .map(|index| {
                json!({
                    "index":index, "id":format!("call_{index}"), "type":"function",
                    "function":{"name":"mcp_demo__greet","arguments":"{\"message\":\"test\"}"}
                })
            })
            .collect();
        sse(&[json!({"tool_calls":batch})], "tool_calls")
    })
    .await;
    let mut history = Vec::new();
    let failure = turn(
        &mut history,
        "many",
        || Ok(server.model("chat")),
        &server.tools,
        |_| panic!("unexpected event"),
    )
    .await
    .unwrap_err();
    assert!(failure.contains("tool call limit"), "{failure}");
    assert!(server.calls.lock().unwrap().is_empty());
    assert_eq!(history, [Message::user("many")]);
}
