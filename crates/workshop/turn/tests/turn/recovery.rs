use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use runvil_context::{Conversation, Record, SharedItem};
use runvil_types::MessageRole;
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
    let mut history = Conversation::default();
    history
        .push(Record::exact(SharedItem::system("instructions")).unwrap())
        .unwrap();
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
    let projected = history.project().unwrap();
    assert_eq!(projected.len(), 6);
    assert_eq!(projected[1], SharedItem::user(SUMMARY));
    assert_eq!(projected[2], SharedItem::user("third"));
    assert_eq!(projected[5].visible_text(), "echo:fourth");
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
    let mut history = Conversation::default();
    for n in 0..20 {
        history
            .push(Record::user(format!("prompt{n} {}", "📌".repeat(500))))
            .unwrap();
        history
            .push(Record::exact(SharedItem::assistant("x".repeat(2_000))).unwrap())
            .unwrap();
    }
    let mut expected = history.clone();
    expected.push(Record::user("latest")).unwrap();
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
    assert_eq!(history.project().unwrap(), expected.project().unwrap());
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    let prompt = last(&requests[1]);
    assert!(prompt.starts_with(PROMPT) && prompt.len() <= 48_000);
    assert!(prompt.contains("prompt18") && !prompt.contains("prompt0 "));
}

#[tokio::test]
async fn an_overflow_with_nothing_older_to_summarize_fails_immediately() {
    let server = Fixture::serve(false, |_| overflow()).await;
    let mut history = Conversation::default();
    history.push(Record::user("first")).unwrap();
    history
        .push(Record::exact(SharedItem::assistant("reply")).unwrap())
        .unwrap();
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
    assert_eq!(history.project().unwrap()[2], SharedItem::user("second"));
}

#[tokio::test]
async fn precheck_compacts_before_dispatch_when_model_window_is_known() {
    let server = Fixture::serve(false, |req| {
        if last(req).starts_with(PROMPT) {
            sse(&[json!({"content":"compact summary"})], "stop")
        } else {
            echo(req)
        }
    })
    .await;
    // With a 4096-token window, TokenBudget reserves 512 tokens for generation
    // leaving 3584 usable input tokens (~14,336 chars).
    let model = server.model_with_context("chat", NonZeroU32::new(4_096));
    let mut history = Conversation::default();
    history
        .push(Record::exact(SharedItem::system("instructions")).unwrap())
        .unwrap();
    history.push(Record::user("x".repeat(16_000))).unwrap();
    history
        .push(Record::exact(SharedItem::assistant("first reply")).unwrap())
        .unwrap();
    history.push(Record::user("second")).unwrap();
    history
        .push(Record::exact(SharedItem::assistant("second reply")).unwrap())
        .unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let observed = events.clone();
    let answer = turn(
        &mut history,
        "third",
        || Ok(model.clone()),
        &server.tools,
        move |event| observed.lock().unwrap().push(event),
    )
    .await
    .unwrap();
    assert_eq!(answer, "echo:third");
    let requests = server.requests.lock().unwrap();
    // Precheck compacts before sending the overflowing request, so only the
    // summary request and the compacted retry hit the provider.
    assert_eq!(requests.len(), 2);
    assert!(last(&requests[0]).starts_with(PROMPT));
    assert_eq!(last(&requests[1]), "third");
    assert_eq!(
        events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, Event::Compacting(msg) if msg.contains("precheck")))
            .count(),
        1
    );
}

#[tokio::test]
async fn failed_soft_compaction_falls_through_and_sends_original_request() {
    let server = Fixture::serve(false, |req| {
        if last(req).starts_with(PROMPT) {
            (StatusCode::INTERNAL_SERVER_ERROR, "summary failed").into_response()
        } else {
            echo(req)
        }
    })
    .await;
    // With a 4096-token window, TokenBudget reserves 512 tokens for generation
    // leaving 3584 usable input tokens (~14,336 chars). Soft threshold is 85%
    // (~3046 tokens / ~12,184 chars). Keep total below 3584 and above 3046.
    let model = server.model_with_context("chat", NonZeroU32::new(4_096));
    let mut history = Conversation::default();
    history
        .push(Record::exact(SharedItem::system("instructions")).unwrap())
        .unwrap();
    history.push(Record::user("x".repeat(12_800))).unwrap();
    history
        .push(Record::exact(SharedItem::assistant("first reply")).unwrap())
        .unwrap();
    history.push(Record::user("second")).unwrap();
    history
        .push(Record::exact(SharedItem::assistant("second reply")).unwrap())
        .unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let observed = events.clone();
    let answer = turn(
        &mut history,
        "third",
        || Ok(model.clone()),
        &server.tools,
        move |event| observed.lock().unwrap().push(event),
    )
    .await
    .unwrap();
    assert_eq!(answer, "echo:third");
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(last(&requests[0]).starts_with(PROMPT));
    assert_eq!(last(&requests[1]), "third");
    assert!(
        !events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, Event::Compacting(_)))
    );
}

#[tokio::test]
async fn repeated_tool_errors_return_to_the_model_until_the_round_limit() {
    let server = Fixture::serve(false, |_| calls("two")).await;
    let mut history = Conversation::default();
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
    let projected = history.project().unwrap();
    assert_eq!(projected.len(), 1 + 31 * 3);
    assert_eq!(projected.last().unwrap().role, MessageRole::Tool);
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
    let mut history = Conversation::default();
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
    assert_eq!(
        history.project().unwrap().as_ref(),
        [SharedItem::user("many")]
    );
}
