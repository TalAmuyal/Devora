//! The app, as an agent's `debi` reaches it: its IPC server (`devora-ipc`), on `DEVORA_IPC_PORT`, proven by the agent's
//! key (`devora_agent_space::AGENT_KEY`), both of which the agent's launch sets.

use std::io::{Read, Write};

const PORT: &str = "DEVORA_IPC_PORT";

pub struct App {
    port: u16,
    pub key: String,
}

impl App {
    /// The app the agent was launched by; none outside an agent.
    pub fn from_environment() -> Option<Self> {
        let key = std::env::var(devora_agent_space::AGENT_KEY).ok()?;
        let port = std::env::var(PORT).ok()?.parse().ok()?;
        Some(Self { port, key })
    }

    /// Posts `request` to the app's `route` and returns its JSON answer, or what went wrong.
    pub fn ask(
        &self,
        route: &str,
        request: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.ask_within(route, request, None)
    }

    /// As `ask`, failing when the app takes longer than `limit` to connect, or to answer.
    pub fn ask_within(
        &self,
        route: &str,
        request: serde_json::Value,
        limit: Option<std::time::Duration>,
    ) -> Result<serde_json::Value, String> {
        let unreachable =
            |error: std::io::Error| format!("can't reach Devora (port {}): {error}", self.port);
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut stream = match limit {
            Some(limit) => std::net::TcpStream::connect_timeout(&address, limit),
            None => std::net::TcpStream::connect(address),
        }
        .map_err(unreachable)?;
        stream.set_read_timeout(limit).map_err(unreachable)?;
        stream.set_write_timeout(limit).map_err(unreachable)?;
        let body = request.to_string();
        write!(
            stream,
            "POST {route} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .map_err(unreachable)?;
        let mut response = String::new();
        stream
            .read_to_string(&mut response)
            .map_err(|error| match (limit, error.kind()) {
                (Some(limit), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    format!(
                        "Devora (port {}) didn't answer within {}s",
                        self.port,
                        limit.as_secs()
                    )
                }
                _ => unreachable(error),
            })?;
        let status: u16 = response
            .get(9..12)
            .and_then(|status| status.parse().ok())
            .unwrap_or(0);
        let answer: serde_json::Value = response
            .split_once("\r\n\r\n")
            .and_then(|(_, body)| serde_json::from_str(body).ok())
            .unwrap_or_default();
        if status != 200 {
            return Err(answer["error"].as_str().map_or_else(
                || format!("Devora answered {status}"),
                |error| format!("Devora: {error}"),
            ));
        }
        Ok(answer)
    }
}
