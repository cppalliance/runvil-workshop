//! End-to-end chat gates using the production broker, decoder and dispatch.

mod recovery;
mod support;

use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::response::IntoResponse;
use runvil_context::{Conversation, Record, SharedItem};
use runvil_types::MessageRole;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::timeout;
use workshop_turn::{Event, turn};

use support::{DEADLINE, Fixture, calls, echo, hang, last, sse};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spawned_turn_dispatches_real_tools_in_order_and_reselects_for_followup() {
    use MessageRole::{Assistant, Tool, User};

    let server = Fixture::serve(true, |request| match last(request) {
        "greet" => calls("two"),
        "next" => echo(request),
        _ => sse(
            &[
                json!({"reasoning_content":"mm"}),
                json!({"content":"an"}),
                json!({"content":"swer"}),
            ],
            "stop",
        ),
    })
    .await;
    let requests = server.requests.clone();
    let dispatched = server.calls.clone();
    let events = Arc::new(Mutex::new(Vec::new()));
    let observed = events.clone();
    let job = tokio::spawn(async move {
        let mut history = Conversation::default();
        let mut selected = [server.model("first"), server.model("second")].into_iter();
        let result = turn(
            &mut history,
            "greet",
            || selected.next().ok_or_else(|| "extra selection".into()),
            &server.tools,
            move |event| observed.lock().unwrap().push(event),
        )
        .await
        .unwrap();
        assert_eq!(result, "answer");
        assert_eq!(
            turn(
                &mut history,
                "next",
                || Ok(server.model("third")),
                &server.tools,
                |_| {}
            )
            .await
            .unwrap(),
            "echo:next"
        );
        history
    });
    let history = timeout(DEADLINE, job).await.unwrap().unwrap();
    let projected = history.project().unwrap();
    assert_eq!(
        projected.iter().map(SharedItem::role).collect::<Vec<_>>(),
        [User, Assistant, Tool, Tool, Assistant, User, Assistant]
    );
    assert_eq!(projected[4].visible_text(), "answer");
    let dispatched = dispatched.lock().unwrap();
    assert_eq!(dispatched.len(), 2);
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0]["model"], "first");
    assert_eq!(requests[1]["model"], "second");
    assert_eq!(requests[2]["model"], "third");
    for request in requests.iter() {
        assert_eq!(request["stream"], true);
        assert!(
            request["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["function"]["name"] == "mcp_demo__greet")
        );
    }
    let messages = &requests[1]["messages"];
    assert_eq!(messages.as_array().unwrap().len(), 4);
    let events = events.lock().unwrap();
    let Event::Reply(first) = &events[0] else {
        panic!("expected the full tool batch before its results");
    };
    let calls = first.pending_calls();
    assert_eq!(calls.len(), 2);
    for (index, (id, message)) in [("z", "one"), ("a", "two")].into_iter().enumerate() {
        assert_eq!(dispatched[index]["name"], "greet");
        assert_eq!(dispatched[index]["arguments"]["message"], message);
        assert_eq!(messages[1]["tool_calls"][index]["id"], id);
        let tool = &messages[index + 2];
        assert_eq!(tool["role"], "tool");
        assert_eq!(tool["tool_call_id"], id);
        assert_eq!(
            serde_json::from_str::<Value>(tool["content"].as_str().unwrap()).unwrap(),
            json!({"untrusted_tool_output":format!("hi {message}")})
        );
        assert_eq!(calls[index].id, id);
        assert_eq!(calls[index].arguments["message"], message);
        assert!(
            matches!(&events[index+1], Event::ToolResult(result) if result.call_id == id && !result.is_error)
        );
    }
    assert_eq!(
        &events[3..6],
        &[
            Event::Reasoning("mm".into()),
            Event::Text("an".into()),
            Event::Text("swer".into()),
        ]
    );
    assert!(matches!(&events[6], Event::Reply(reply) if reply.visible_text() == "answer"));
    assert_eq!(events.len(), 7);
    let next = &requests[2]["messages"];
    assert_eq!(&next.as_array().unwrap()[..4], messages.as_array().unwrap());
    assert_eq!(next[4]["content"], "answer");
    assert_eq!(next[5]["content"], "next");
}

#[tokio::test]
async fn dropping_a_live_stream_retains_only_the_input_for_recovery() {
    let server = Fixture::serve(false, |req| {
        if last(req) == "hang" {
            hang()
        } else {
            echo(req)
        }
    })
    .await;
    let model = server.model("test");
    let mut history = Conversation::default();
    let (send, mut recv) = mpsc::unbounded_channel();
    tokio::select! {
        result = turn(&mut history, "hang", || Ok(model.clone()), &server.tools,
            move |event| send.send(event).unwrap()) => panic!("unexpected completion: {result:?}"),
        event = timeout(DEADLINE, recv.recv()) => assert_eq!(event.unwrap(), Some(Event::Text("nev".into()))),
    }
    assert_eq!(
        history.project().unwrap().as_ref(),
        [SharedItem::user("hang")]
    );
    assert_eq!(recv.recv().await, None);
    let text = turn(
        &mut history,
        "after cancel",
        || Ok(model.clone()),
        &server.tools,
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(text, "echo:hang\n\nafter cancel");
    let projected = history.project().unwrap();
    assert_eq!(projected[0], SharedItem::user("hang"));
    assert_eq!(projected[1], SharedItem::user("after cancel"));
    assert_eq!(projected.len(), 3);
}

#[tokio::test]
async fn dropping_the_second_tool_never_commits_an_incomplete_exchange() {
    let server = Fixture::serve(true, |req| {
        if last(req) == "wait" {
            calls("block")
        } else {
            echo(req)
        }
    })
    .await;
    let model = server.model("test");
    let mut history = Conversation::default();
    history.push(Record::user("old")).unwrap();
    history
        .push(Record::exact(SharedItem::assistant("old answer")).unwrap())
        .unwrap();
    tokio::select! {
        result = turn(&mut history, "wait", || Ok(model.clone()), &server.tools, |_| {}) => panic!("unexpected completion: {result:?}"),
        ready = timeout(DEADLINE, server.blocked.notified()) => ready.unwrap(),
    }
    assert_eq!(server.calls.lock().unwrap().len(), 2);
    assert_eq!(
        history.project().unwrap().as_ref(),
        [
            SharedItem::user("old"),
            SharedItem::assistant("old answer"),
            SharedItem::user("wait")
        ]
    );
    let next = turn(
        &mut history,
        "new",
        || Ok(model.clone()),
        &server.tools,
        |_| {},
    );
    assert_eq!(
        timeout(DEADLINE, next).await.unwrap().unwrap(),
        "echo:wait\n\nnew"
    );
}

#[tokio::test]
async fn model_failure_preserves_input_and_excludes_server_detail() {
    let server = Fixture::serve(false, |req| match last(req) {
        "fail" => (StatusCode::BAD_REQUEST, "internal fixture detail").into_response(),
        _ => echo(req),
    })
    .await;
    let model = server.model("test");
    let mut history = Conversation::default();
    let failure = turn(
        &mut history,
        "fail",
        || Ok(model.clone()),
        &server.tools,
        |_| {},
    )
    .await
    .unwrap_err();
    assert!(failure.starts_with("Model turn failed"));
    assert!(!failure.contains("internal fixture detail"));
    let text = turn(
        &mut history,
        "recovered",
        || Ok(model.clone()),
        &server.tools,
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(text, "echo:fail\n\nrecovered");
}
