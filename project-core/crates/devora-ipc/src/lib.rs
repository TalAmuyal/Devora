//! The app's local IPC server: an HTTP server on `127.0.0.1` through which tools inside its terminals reach the UI.
//!
//! Terminals and agents find it through `DEVORA_IPC_PORT` (see `devora_terminal`).
//! `POST /preview/open` (sent by `debi preview`) is handed to the UI through a callback; `POST /agent/github` (sent by
//! an agent's `debi gh`) and `POST /agent/memory-core` (sent by an agent's `debi agent memory-core`, its SessionStart
//! hook) to the agents' host, where there is one, which checks the agent's key.
//! The server runs on its own thread, so it needs no async runtime from the UI.

use std::io;
use std::sync::Arc;

use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;

/// A request to render the file at `path` in a preview pane beside the terminal `pty_id`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewOpen {
    /// The terminal's `DEVORA_PTY_ID`.
    pub pty_id: u32,
    pub path: String,
    /// Open another pane instead of replacing the current preview.
    pub stack: bool,
}

/// What an agent's `debi gh` asks of the app, authenticated by the agent's own key (`DEVORA_AGENT_KEY`).
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", tag = "ask")]
pub enum AgentGitHub {
    /// The token its `gh` runs with for `repo` (`owner/name`); none when the agent acts as the user.
    Token { key: String, repo: String },
    /// GitHub refused the token its `gh` ran with for `repo` (a 401), so the next is minted afresh.
    Refused { key: String, repo: String },
    /// What its `gh` posted on `repo`: the item's ID where `gh`'s answer gave one, else its text.
    Posted {
        key: String,
        repo: String,
        id: Option<u64>,
        text: Option<String>,
    },
}

impl std::fmt::Debug for AgentGitHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentGitHub::Token { repo, .. } => f
                .debug_struct("Token")
                .field("repo", repo)
                .finish_non_exhaustive(),
            AgentGitHub::Refused { repo, .. } => f
                .debug_struct("Refused")
                .field("repo", repo)
                .finish_non_exhaustive(),
            AgentGitHub::Posted { repo, id, .. } => f
                .debug_struct("Posted")
                .field("repo", repo)
                .field("id", id)
                .finish_non_exhaustive(),
        }
    }
}

/// What an agent's SessionStart hook asks of the app: what to print, which loads its memory core.
#[derive(Clone, Deserialize, Serialize)]
pub struct AgentMemoryCore {
    pub key: String,
    /// The hook's `source`: `startup`, `resume`, `clear` or `compact`.
    pub source: String,
}

impl std::fmt::Debug for AgentMemoryCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentMemoryCore")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

/// Answers an agent's `AgentMemoryCore`: the text its hook prints, or why it was refused.
pub type AgentMemoryCoreHandler = Box<
    dyn Fn(
            AgentMemoryCore,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>
        + Send
        + Sync,
>;

/// Answers an agent's `AgentGitHub`: the answer's JSON, or why it was refused.
pub type AgentGitHubHandler = Box<
    dyn Fn(
            AgentGitHub,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<serde_json::Value, String>> + Send>,
        > + Send
        + Sync,
>;

/// How the UI handles the server's requests and failures.
pub struct IpcHandlers {
    /// Handles `POST /preview/open`; an error fails the request with a 500.
    pub on_preview_open: Box<dyn Fn(PreviewOpen) -> Result<(), String> + Send + Sync>,
    /// Handles `POST /agent/github`, in a host that runs agents; without one it is a 404. A refusal is a 403.
    pub on_agent_github: Option<AgentGitHubHandler>,
    /// Handles `POST /agent/memory-core` as `on_agent_github` does `/agent/github`; the answer is `{"text": …}`.
    pub on_agent_memory_core: Option<AgentMemoryCoreHandler>,
    /// Reports a failure that no request can carry back, such as a failed accept.
    pub on_error: Box<dyn Fn(&str) + Send + Sync>,
}

pub struct IpcServer {
    port: u16,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
    }
}

impl IpcServer {
    pub fn port(&self) -> u16 {
        self.port
    }
}

/// Binds a free port on `127.0.0.1` and serves it on a new thread until the owner is dropped.
pub fn start(handlers: IpcHandlers) -> io::Result<IpcServer> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()?;
    let handlers = Arc::new(handlers);

    let (shutdown, stopped) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("devora-ipc".into())
        .spawn(move || runtime.block_on(serve(listener, handlers, stopped)))?;

    Ok(IpcServer {
        port,
        shutdown: Some(shutdown),
    })
}

async fn serve(
    listener: std::net::TcpListener,
    handlers: Arc<IpcHandlers>,
    mut stopped: tokio::sync::oneshot::Receiver<()>,
) {
    let listener = match TcpListener::from_std(listener) {
        Ok(listener) => listener,
        Err(e) => {
            (handlers.on_error)(&format!("IPC server failed to start: {e}"));
            return;
        }
    };

    loop {
        use std::future::Future;
        let accept = listener.accept();
        let mut accept = std::pin::pin!(accept);
        let accepted = std::future::poll_fn(|cx| {
            if std::pin::Pin::new(&mut stopped).poll(cx).is_ready() {
                return std::task::Poll::Ready(None);
            }
            accept.as_mut().poll(cx).map(Some)
        })
        .await;
        let Some(accepted) = accepted else { return };
        let stream = match accepted {
            Ok((stream, _addr)) => stream,
            Err(e) => {
                (handlers.on_error)(&format!("IPC server accept failed: {e}"));
                continue;
            }
        };

        let io = hyper_util::rt::TokioIo::new(stream);
        let handlers = handlers.clone();
        tokio::spawn(async move {
            let service = service_fn(move |req| handle(req, handlers.clone()));
            let _ = http1::Builder::new().serve_connection(io, service).await;
        });
    }
}

async fn handle(
    req: Request<Incoming>,
    handlers: Arc<IpcHandlers>,
) -> Result<Response<Full<Bytes>>, hyper::Error> {
    let (parts, body) = req.into_parts();

    match (&parts.method, parts.uri.path()) {
        // Fire-and-forget: render a file in a preview pane beside the terminal.
        (&Method::POST, "/preview/open") => {
            let request: PreviewOpen = match parse_json_body(body).await {
                Ok(request) => request,
                Err(message) => return Ok(error_response(StatusCode::BAD_REQUEST, &message)),
            };
            Ok(match (handlers.on_preview_open)(request) {
                Ok(()) => json_response(StatusCode::OK, &serde_json::json!({ "ok": true })),
                Err(message) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &message),
            })
        }
        (&Method::POST, "/agent/github") => {
            let Some(on_agent_github) = &handlers.on_agent_github else {
                let _ = body.collect().await;
                return Ok(error_response(
                    StatusCode::NOT_FOUND,
                    "this app runs no agents",
                ));
            };
            let request: AgentGitHub = match parse_json_body(body).await {
                Ok(request) => request,
                Err(message) => return Ok(error_response(StatusCode::BAD_REQUEST, &message)),
            };
            Ok(match on_agent_github(request).await {
                Ok(answer) => json_response(StatusCode::OK, &answer),
                Err(message) => error_response(StatusCode::FORBIDDEN, &message),
            })
        }
        (&Method::POST, "/agent/memory-core") => {
            let Some(on_agent_memory_core) = &handlers.on_agent_memory_core else {
                let _ = body.collect().await;
                return Ok(error_response(
                    StatusCode::NOT_FOUND,
                    "this app runs no agents",
                ));
            };
            let request: AgentMemoryCore = match parse_json_body(body).await {
                Ok(request) => request,
                Err(message) => return Ok(error_response(StatusCode::BAD_REQUEST, &message)),
            };
            Ok(match on_agent_memory_core(request).await {
                Ok(text) => json_response(StatusCode::OK, &serde_json::json!({ "text": text })),
                Err(message) => error_response(StatusCode::FORBIDDEN, &message),
            })
        }
        _ => {
            // Read the body even so: closing the connection with it unread makes the kernel reset it, which can discard the response before the client reads it.
            let _ = body.collect().await;
            Ok(error_response(StatusCode::NOT_FOUND, "not found"))
        }
    }
}

/// The largest request body the server reads: any local process can reach it.
const BODY_LIMIT: usize = 1024 * 1024;

async fn parse_json_body<T: serde::de::DeserializeOwned>(body: Incoming) -> Result<T, String> {
    let bytes = http_body_util::Limited::new(body, BODY_LIMIT)
        .collect()
        .await
        .map_err(|_| format!("failed to read body (at most {BODY_LIMIT} bytes)"))?
        .to_bytes();
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid json: {e}"))
}

fn json_response(status: StatusCode, body: &serde_json::Value) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header("Content-Type", "application/json")
        .body(Full::new(Bytes::from(body.to_string())))
        .expect("a status and a static header always make a valid response")
}

fn error_response(status: StatusCode, message: &str) -> Response<Full<Bytes>> {
    json_response(status, &serde_json::json!({ "error": message }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::Mutex;

    /// Starts a server whose preview handler records each request and answers with `reply`.
    fn server(reply: Result<(), String>) -> (IpcServer, Arc<Mutex<Vec<PreviewOpen>>>) {
        let opened = Arc::new(Mutex::new(Vec::new()));
        let sink = opened.clone();
        let server = start(IpcHandlers {
            on_preview_open: Box::new(move |request| {
                sink.lock().unwrap().push(request);
                reply.clone()
            }),
            on_agent_github: None,
            on_agent_memory_core: None,
            on_error: Box::new(|message| panic!("unexpected IPC error: {message}")),
        })
        .unwrap();
        (server, opened)
    }

    /// Sends one request and returns the status code and body.
    fn send(server: &IpcServer, method: &str, path: &str, body: &str) -> (u16, String) {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", server.port())).unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let status = response[9..12].parse().unwrap();
        let body = response.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        (status, body)
    }

    #[test]
    fn dropping_the_owner_releases_the_listener_and_handlers() {
        let (server, opened) = server(Ok(()));
        let port = server.port();
        drop(server);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while Arc::strong_count(&opened) != 1 {
            assert!(
                std::time::Instant::now() < deadline,
                "IPC handler was retained after shutdown"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    }

    #[test]
    fn preview_open_reaches_the_ui() {
        let (server, opened) = server(Ok(()));

        let (status, body) = send(
            &server,
            "POST",
            "/preview/open",
            r#"{"ptyId": 3, "path": "/tmp/notes.md", "stack": true}"#,
        );

        assert_eq!((status, body.as_str()), (200, r#"{"ok":true}"#));
        assert_eq!(
            *opened.lock().unwrap(),
            [PreviewOpen {
                pty_id: 3,
                path: "/tmp/notes.md".into(),
                stack: true,
            }]
        );
    }

    #[test]
    fn a_malformed_preview_request_is_rejected_before_the_ui() {
        let (server, opened) = server(Ok(()));

        let (status, body) = send(&server, "POST", "/preview/open", r#"{"ptyId": 3}"#);

        assert_eq!(status, 400);
        assert!(body.contains("invalid json"), "{body}");
        assert!(opened.lock().unwrap().is_empty());
    }

    #[test]
    fn a_ui_failure_fails_the_request() {
        let (server, _) = server(Err("failed to emit event".into()));

        let (status, body) = send(
            &server,
            "POST",
            "/preview/open",
            r#"{"ptyId": 3, "path": "/tmp/notes.md", "stack": false}"#,
        );

        assert_eq!(
            (status, body.as_str()),
            (500, r#"{"error":"failed to emit event"}"#)
        );
    }

    #[test]
    fn a_body_past_the_limit_is_refused_before_any_handler() {
        let (server, opened) = server(Ok(()));
        let huge = format!(
            r#"{{"ptyId":1,"path":"{}","stack":false}}"#,
            "x".repeat(BODY_LIMIT)
        );
        assert_eq!(send(&server, "POST", "/preview/open", &huge).0, 400);
        assert!(opened.lock().unwrap().is_empty());
    }

    #[test]
    fn other_routes_are_not_found() {
        let (server, opened) = server(Ok(()));

        assert_eq!(send(&server, "GET", "/preview/open", "").0, 404);
        assert_eq!(send(&server, "POST", "/elsewhere", "{}").0, 404);
        assert!(opened.lock().unwrap().is_empty());
    }

    #[test]
    fn the_ui_serializes_a_preview_in_the_request_shape() {
        let request = PreviewOpen {
            pty_id: 3,
            path: "/tmp/notes.md".into(),
            stack: false,
        };

        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            serde_json::json!({ "ptyId": 3, "path": "/tmp/notes.md", "stack": false })
        );
    }

    #[test]
    fn an_agents_github_request_reaches_its_host_whose_refusal_is_a_403_and_without_one_it_is_not_found(
    ) {
        let (server, _) = server(Ok(()));
        let ask = r#"{"ask":"token","key":"k","repo":"o/r"}"#;
        assert_eq!(send(&server, "POST", "/agent/github", ask).0, 404);

        let asked = Arc::new(Mutex::new(Vec::new()));
        let sink = asked.clone();
        let server = start(IpcHandlers {
            on_preview_open: Box::new(|_| Ok(())),
            on_agent_github: Some(Box::new(move |request| {
                sink.lock().unwrap().push(format!("{request:?}"));
                Box::pin(async move {
                    match request {
                        AgentGitHub::Token { key, .. } if key == "k" => {
                            Ok(serde_json::json!({"token": "t"}))
                        }
                        _ => Err("not an agent's key".to_string()),
                    }
                })
            })),
            on_agent_memory_core: None,
            on_error: Box::new(|message| panic!("unexpected IPC error: {message}")),
        })
        .unwrap();
        assert_eq!(
            send(&server, "POST", "/agent/github", ask),
            (200, r#"{"token":"t"}"#.into())
        );
        let wrong = r#"{"ask":"posted","key":"x","repo":"o/r","id":7,"text":null}"#;
        assert_eq!(send(&server, "POST", "/agent/github", wrong).0, 403);
        assert_eq!(
            *asked.lock().unwrap(),
            [
                r#"Token { repo: "o/r", .. }"#,
                r#"Posted { repo: "o/r", id: Some(7), .. }"#
            ],
            "the key never reaches a debug print"
        );
    }

    #[test]
    fn an_agents_memory_core_request_is_answered_with_its_text_and_a_refusal_is_a_403() {
        let server = start(IpcHandlers {
            on_preview_open: Box::new(|_| Ok(())),
            on_agent_github: None,
            on_agent_memory_core: Some(Box::new(|request| {
                Box::pin(async move {
                    match request.key.as_str() {
                        "k" => Ok(format!("core for {}", request.source)),
                        _ => Err("not an agent's key".to_string()),
                    }
                })
            })),
            on_error: Box::new(|message| panic!("unexpected IPC error: {message}")),
        })
        .unwrap();
        assert_eq!(
            send(
                &server,
                "POST",
                "/agent/memory-core",
                r#"{"key":"k","source":"compact"}"#
            ),
            (200, r#"{"text":"core for compact"}"#.into())
        );
        let wrong = r#"{"key":"x","source":"startup"}"#;
        assert_eq!(send(&server, "POST", "/agent/memory-core", wrong).0, 403);
    }
}
