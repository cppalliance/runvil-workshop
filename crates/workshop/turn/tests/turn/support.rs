//! A loopback chat stream and a real MCP endpoint for the linked Plugin.

#![cfg(test)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use futures_util::{StreamExt, stream};
use runvil_host::client::{BaseUrl, Broker, BrokerConfig, Endpoint, provider_by_name};
use runvil_host::vfs::{MemoryBackend, VfsRef};
use runvil_types::{ModelDescriptor, ModelId};
use serde_json::{Value, json};
use tokio::sync::Notify;
use workshop_tools::Tools;

pub(crate) const DEADLINE: Duration = Duration::from_secs(10);

pub(crate) struct Fixture {
    endpoint: Endpoint,
    pub(crate) tools: Tools,
    pub(crate) requests: Arc<Mutex<Vec<Value>>>,
    pub(crate) calls: Arc<Mutex<Vec<Value>>>,
    pub(crate) blocked: Arc<Notify>,
}

impl Fixture {
    pub(crate) async fn serve(
        mcp: bool,
        complete: impl Fn(&Value) -> Response + Send + Sync + Clone + 'static,
    ) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let received = calls.clone();
        let blocked = Arc::new(Notify::new());
        let notify = blocked.clone();
        let app = Router::new()
            .route(
                "/chat/completions",
                post(move |Json(body): Json<Value>| async move {
                    let response = complete(&body);
                    captured.lock().unwrap().push(body);
                    response
                }),
            )
            .route(
                "/mcp",
                post(move |Json(body): Json<Value>| async move {
                    let result = match body["method"].as_str().unwrap() {
                        "initialize" => json!({
                            "protocolVersion": body["params"]["protocolVersion"],
                            "capabilities":{"tools":{}},
                            "serverInfo":{"name":"fixture","version":"1"}
                        }),
                        "notifications/initialized" => return StatusCode::ACCEPTED.into_response(),
                        "tools/list" => json!({"tools":[{
                            "name":"greet","description":"Greet","inputSchema":{"type":"object"}
                        }]}),
                        "tools/call" => {
                            let params = &body["params"];
                            received.lock().unwrap().push(params.clone());
                            let message = params["arguments"]["message"].as_str().unwrap();
                            if message == "block" {
                                notify.notify_one();
                                return std::future::pending().await;
                            }
                            json!({"content":[{"type":"text","text":format!("hi {message}")}]})
                        }
                        _ => return StatusCode::BAD_REQUEST.into_response(),
                    };
                    Json(json!({"jsonrpc":"2.0","id":body["id"],"result":result})).into_response()
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let endpoint = Endpoint::new(
            "local",
            provider_by_name("openai").unwrap(),
            BaseUrl::new(&base).unwrap(),
            None,
        )
        .unwrap();
        let servers = if mcp {
            json!({"demo":{"url":format!("{base}/mcp")}})
        } else {
            json!({})
        };
        let tools = Tools::new(None, servers, VfsRef::new(MemoryBackend::new()), None).unwrap();
        Self {
            endpoint,
            tools,
            requests,
            calls,
            blocked,
        }
    }

    pub(crate) fn model(&self, name: &str) -> (Arc<Broker>, ModelDescriptor) {
        self.model_with_context(name, None)
    }

    pub(crate) fn model_with_context(
        &self,
        name: &str,
        context: Option<std::num::NonZeroU32>,
    ) -> (Arc<Broker>, ModelDescriptor) {
        let info =
            ModelDescriptor::new(ModelId::new("local", name).unwrap(), "Chat", context, None);
        let config = BrokerConfig::new(vec![self.endpoint.clone()])
            .with_model(format!("local/{name}"))
            .with_model_info(info.clone());
        (Arc::new(Broker::new(config).unwrap()), info)
    }
}

pub(crate) fn last(request: &Value) -> &str {
    request["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap()
}

fn chunk(delta: &Value, reason: Option<&str>) -> String {
    let value = json!({"choices":[{"index":0,"delta":delta,"finish_reason":reason}]});
    format!("data: {value}\n\n")
}

pub(crate) fn sse(deltas: &[Value], reason: &str) -> Response {
    let mut body = chunk(&json!({"role":"assistant"}), None);
    for delta in deltas {
        body.push_str(&chunk(delta, None));
    }
    body.push_str(&chunk(&json!({}), Some(reason)));
    body.push_str("data: [DONE]\n\n");
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

pub(crate) fn echo(request: &Value) -> Response {
    sse(
        &[json!({"content":"echo:"}), json!({"content":last(request)})],
        "stop",
    )
}

pub(crate) fn hang() -> Response {
    let opening = chunk(&json!({"content":"nev"}), None);
    let stream = stream::iter([Ok::<_, std::io::Error>(opening)]).chain(stream::pending());
    (
        [(header::CONTENT_TYPE, "text/event-stream")],
        Body::from_stream(stream),
    )
        .into_response()
}

// The second id sorts before the first. The first call's arguments arrive in
// pieces, and neither call may run until the stream ends successfully.
pub(crate) fn calls(second: &str) -> Response {
    sse(
        &[
            json!({"tool_calls":[
                {"index":0,"id":"z","type":"function",
                 "function":{"name":"mcp_demo__greet","arguments":"{\"mess"}},
                {"index":1,"id":"a","type":"function",
                 "function":{"name":"mcp_demo__greet","arguments":json!({"message":second}).to_string()}}
            ]}),
            json!({"tool_calls":[{"index":0,"function":{"arguments":"age\":\"one\"}"}}]}),
        ],
        "tool_calls",
    )
}
