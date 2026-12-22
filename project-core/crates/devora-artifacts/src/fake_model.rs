//! The model the CLI talks to: a Messages API on loopback whose only answers are the planned tool calls and then the
//! end of the turn, so that what the CLI prints is the connector's own results and never a model's words.
//!
//! The CLI sends the user's login token to it, in the request's headers: it binds `127.0.0.1` only, and never reads or
//! keeps a header. It has no log at all, so the token can't reach one.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use serde_json::{json, Value};

use crate::Call;

/// The calls a run makes, and whether the model has asked for them yet: it asks once per run, whatever the CLI's later
/// requests look like, since a call can be a write (a reply) that must never be made twice.
struct Plan {
    calls: Vec<Call>,
    emitted: AtomicBool,
}

/// The model's answers, served until it is dropped.
pub(crate) struct FakeModel {
    port: u16,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Drop for FakeModel {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
    }
}

impl FakeModel {
    /// Binds a free port on loopback, before the CLI starts, and serves it on a thread of its own.
    pub(crate) fn start(calls: Vec<Call>) -> io::Result<FakeModel> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()?;
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        let plan = Arc::new(Plan {
            calls,
            emitted: AtomicBool::new(false),
        });
        std::thread::Builder::new()
            .name("devora-artifacts-model".into())
            .spawn(move || runtime.block_on(serve(listener, plan, stopped)))?;
        Ok(FakeModel {
            port,
            shutdown: Some(shutdown),
        })
    }

    pub(crate) fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

async fn serve(
    listener: std::net::TcpListener,
    plan: Arc<Plan>,
    mut stopped: tokio::sync::oneshot::Receiver<()>,
) {
    let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
        return;
    };
    loop {
        let accepted = tokio::select! {
            _ = &mut stopped => return,
            accepted = listener.accept() => accepted,
        };
        let Ok((stream, _)) = accepted else { continue };
        let plan = plan.clone();
        tokio::spawn(async move {
            let service = service_fn(move |request| answer(request, plan.clone()));
            let _ = http1::Builder::new()
                .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
                .await;
        });
    }
}

async fn answer(
    request: Request<Incoming>,
    plan: Arc<Plan>,
) -> Result<Response<Full<Bytes>>, hyper::Error> {
    if request.method() != Method::POST {
        return Ok(reply(StatusCode::NOT_FOUND, "text/plain", Vec::new()));
    }
    let counting = request.uri().path().ends_with("/count_tokens");
    let body = request.into_body().collect().await?.to_bytes();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if counting {
        return Ok(reply(
            StatusCode::OK,
            "application/json",
            json!({"input_tokens": 1}).to_string().into_bytes(),
        ));
    }
    let (content, stop_reason) = turn(&body, &plan.calls, &plan.emitted);
    let model = body["model"].as_str().unwrap_or("devora-artifacts");
    if body["stream"].as_bool() == Some(true) {
        return Ok(reply(
            StatusCode::OK,
            "text/event-stream",
            events(model, &content, stop_reason).into_bytes(),
        ));
    }
    let message = json!({
        "id": "msg_devora", "type": "message", "role": "assistant", "model": model, "content": content,
        "stop_reason": stop_reason, "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1},
    });
    Ok(reply(
        StatusCode::OK,
        "application/json",
        message.to_string().into_bytes(),
    ))
}

/// The model's turn: every planned call at once, the first time a request offers all of their tools and answers none
/// of them yet; otherwise (the calls were asked for already, their results came back, or a request of the CLI's own)
/// the end of the turn.
fn turn(body: &Value, calls: &[Call], emitted: &AtomicBool) -> (Vec<Value>, &'static str) {
    let offered = |name: &str| {
        body["tools"]
            .as_array()
            .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == name))
    };
    let answered = body["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .and_then(|last| last["content"].as_array())
        .is_some_and(|content| content.iter().any(|block| block["type"] == "tool_result"));
    if !answered
        && calls.iter().all(|call| offered(&call.tool_name()))
        && !emitted.swap(true, Ordering::AcqRel)
    {
        let uses = calls
            .iter()
            .enumerate()
            .map(|(index, call)| {
                json!({"type": "tool_use", "id": crate::tool_use_id(index), "name": call.tool_name(), "input": call.input})
            })
            .collect();
        return (uses, "tool_use");
    }
    (vec![json!({"type": "text", "text": "done"})], "end_turn")
}

/// The turn as the streaming API sends it (server-sent events).
fn events(model: &str, content: &[Value], stop_reason: &str) -> String {
    let mut events = vec![json!({"type": "message_start", "message": {
        "id": "msg_devora", "type": "message", "role": "assistant", "model": model, "content": [],
        "stop_reason": null, "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1},
    }})];
    for (index, block) in content.iter().enumerate() {
        let (start, delta) = if block["type"] == "text" {
            (
                json!({"type": "text", "text": ""}),
                json!({"type": "text_delta", "text": block["text"]}),
            )
        } else {
            let mut start = block.clone();
            start["input"] = json!({});
            (
                start,
                json!({"type": "input_json_delta", "partial_json": block["input"].to_string()}),
            )
        };
        events.push(json!({"type": "content_block_start", "index": index, "content_block": start}));
        events.push(json!({"type": "content_block_delta", "index": index, "delta": delta}));
        events.push(json!({"type": "content_block_stop", "index": index}));
    }
    events.push(json!({"type": "message_delta", "delta": {"stop_reason": stop_reason, "stop_sequence": null}, "usage": {"output_tokens": 1}}));
    events.push(json!({"type": "message_stop"}));
    events
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap_or("")
            )
        })
        .collect()
}

fn reply(status: StatusCode, kind: &str, body: Vec<u8>) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from(body)));
    *response.status_mut() = status;
    if let Ok(kind) = kind.parse() {
        response.headers_mut().insert("content-type", kind);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(slug: &str) -> Call {
        Call::read_threads(slug)
    }

    fn offering(names: &[&str]) -> Value {
        json!({"tools": names.iter().map(|name| json!({"name": name})).collect::<Vec<_>>(),
               "messages": [{"role": "user", "content": "go"}]})
    }

    #[test]
    fn a_request_that_offers_every_planned_tool_gets_all_the_calls_at_once() {
        let calls = [read("a"), read("b")];
        let (content, stop) = turn(
            &offering(&["Bash", "mcp__claude-artifacts__read_all_comments"]),
            &calls,
            &AtomicBool::new(false),
        );
        assert_eq!(stop, "tool_use");
        assert_eq!(content.len(), 2);
        assert_eq!(content[1]["input"], json!({"slug": "b"}));
        assert_eq!(content[1]["id"], crate::tool_use_id(1));
    }

    #[test]
    fn the_turn_ends_once_results_came_back_or_when_a_tool_is_missing() {
        let calls = [read("a")];
        let mut answered = offering(&["mcp__claude-artifacts__read_all_comments"]);
        answered["messages"] =
            json!([{"role": "user", "content": [{"type": "tool_result", "tool_use_id": "x"}]}]);
        assert_eq!(
            turn(&answered, &calls, &AtomicBool::new(false)).1,
            "end_turn"
        );
        assert_eq!(
            turn(&offering(&["Bash"]), &calls, &AtomicBool::new(false)).1,
            "end_turn"
        );
    }

    #[test]
    fn the_calls_are_asked_for_once_per_run_whatever_comes_after() {
        let calls = [read("a")];
        let emitted = AtomicBool::new(false);
        let request = offering(&["mcp__claude-artifacts__read_all_comments"]);
        assert_eq!(turn(&request, &calls, &emitted).1, "tool_use");
        assert_eq!(turn(&request, &calls, &emitted).1, "end_turn");
    }

    #[test]
    fn a_streamed_tool_call_carries_its_input_as_one_delta() {
        let calls = [read("a")];
        let (content, stop) = turn(
            &offering(&["mcp__claude-artifacts__read_all_comments"]),
            &calls,
            &AtomicBool::new(false),
        );
        let sse = events("m", &content, stop);
        assert!(
            sse.contains(r#""partial_json":"{\"slug\":\"a\"}""#),
            "{sse}"
        );
        assert!(sse.contains(r#""stop_reason":"tool_use""#), "{sse}");
        assert!(sse.ends_with("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"));
    }
}
