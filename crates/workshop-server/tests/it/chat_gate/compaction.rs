//! The compaction gate: a conversation that outgrows the model's context
//! window summarizes its older turns, and every later turn still answers.

use runvil_context::InferenceResponse;

use super::*;

/// The most messages the compacting mock admits in one request; a longer
/// one is refused as a context overflow. System messages do not count, so
/// the gate is the same whether or not the chat agent opens with one.
const MESSAGE_LIMIT: usize = 4;

/// The opening of the chat compactor's summary request.
const SUMMARIZE: &str = "Summarize this conversation:";

/// The opening of the user record a summary replaces older turns with.
const SUMMARY: &str = "Summary of the earlier conversation: ";

/// Whether `request` is the compactor's summary request: its last message
/// opens with [`SUMMARIZE`].
fn is_summary_request(request: &InferWireRequest) -> bool {
    request
        .request
        .messages()
        .last()
        .is_some_and(|message| message.visible_text().starts_with(SUMMARIZE))
}

/// The compacting mock: a request carrying more than [`MESSAGE_LIMIT`]
/// messages is a 400 naming `ContextOverflow`, a summary request returns
/// `summary`, and every other request streams `echo:<last user message>`.
/// Every request is captured.
fn compacting_completions(captured: &CapturedRequests, body: &str) -> Response {
    let request: InferWireRequest =
        serde_json::from_str(body).expect("the request is valid InferWireRequest JSON");
    captured
        .lock()
        .expect("the capture lock is healthy")
        .push(request.clone());
    let model = request.request.model().name();
    let messages = request.request.messages();
    let counted = messages
        .iter()
        .filter(|message| message.role() != MessageRole::System)
        .count();
    if counted > MESSAGE_LIMIT {
        let refusal = Error::specific(
            ErrorCode::ContextOverflow,
            "This request exceeds the model's maximum context length.",
        );
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(GatewayErrorResponse::new(refusal)),
        )
            .into_response();
    }
    if is_summary_request(&request) {
        let summary = InferenceResponse::text(model, "summary").expect("valid summary reply");
        return axum::Json(summary).into_response();
    }
    let last = messages
        .last()
        .expect("the request includes a user message")
        .visible_text();
    echo_stream(model, &last)
}

/// GATE 13 - context overflow. Once the conversation outgrows the
/// model's context window, each overflowing turn reports its failed round,
/// summarizes the turns before the last two into one user record, and
/// answers on the retry; every later turn answers the same way.
#[tokio::test]
async fn gate_context_overflow_summarizes_older_turns_and_later_turns_answer() {
    let server = spawn_gate(&["test-model"], Vec::new(), compacting_completions).await;
    let mut socket = connect_chat(&server.ws_base).await;
    let _session = launch_chat(&mut socket).await;

    // From turn 3 on the uncompressed request exceeds four messages. The long turn
    // is two-byte characters, so its capped excerpt must end on a
    // character boundary for the summary request to be valid UTF-8.
    let long = "é".repeat(50_000);
    let inputs = [long.as_str(), "second", "third", "fourth"];
    for (index, input) in inputs.into_iter().enumerate() {
        next_wait(&mut socket).await;
        answer(&mut socket, input).await;
        if index >= 2 {
            let error = socket
                .recv_until(Duration::from_secs(10), |frame| frame["type"] == "error")
                .await;
            assert!(
                error["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("Model turn failed")),
                "the overflowed round surfaces as a failed model turn: {error}"
            );
        }
        let turn = collect_turn(&mut socket).await;
        assert_eq!(turn.waits, [] as [serde_json::Value; 0]);
        let expected = format!("echo:{input}");
        assert_eq!(delta_text(&turn), expected, "the summary stays private");
        assert_eq!(
            turn.events.last().expect("reply")["event"]["content"],
            expected
        );
    }

    {
        let requests = server.captured.lock().expect("the capture lock is healthy");
        assert_eq!(
            requests.len(),
            8,
            "two plain turns, then an overflow, a summary, and a retry for each of turns 3 and 4"
        );
        let summaries: Vec<usize> = (0..requests.len())
            .filter(|&index| is_summary_request(&requests[index]))
            .collect();
        assert_eq!(summaries, [3, 6], "each overflowing turn summarizes once");
        for (index, previous, current) in [(3, "second", "third"), (6, "third", "fourth")] {
            assert_eq!(requests[index].request.model().name(), "test-model");
            assert_eq!(requests[index].request.tools(), []);
            assert!(!requests[index].stream);
            for (_, content) in role_content_pairs(&requests[index]) {
                assert!(
                    content.len() < 4_000,
                    "each summarized record is capped, so the summary request stays small: \
                     {} characters",
                    content.len()
                );
            }
            let retry = requests
                .get(index + 1)
                .expect("the retried round follows the summary request");
            assert_eq!(
                role_content_pairs(retry),
                [
                    pair("user", &format!("{SUMMARY}summary")),
                    pair("user", previous),
                    pair("assistant", &format!("echo:{previous}")),
                    pair("user", current),
                ],
                "the retry keeps the last two turns after the private summary"
            );
        }
    }
    socket.close().await;
}
