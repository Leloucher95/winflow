//! UI ⇄ agent protocol over a local socket (named pipe on Windows), spec §9.
//! One JSON request line, one JSON response line, then the connection closes.

use interprocess::local_socket::tokio::{prelude::*, Listener, Stream};
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, ToNsName};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;
use ts_rs::TS;
use winflow_core::PowerMode;

pub const SOCKET_NAME: &str = "winflow-agent";
/// The socket to use: `WINFLOW_SOCKET` lets a test profile run beside the real agent of the machine.
pub fn socket_name() -> String {
    socket_name_from(std::env::var("WINFLOW_SOCKET").ok())
}

pub fn socket_name_from(env: Option<String>) -> String {
    env.filter(|name| !name.is_empty())
        .unwrap_or_else(|| SOCKET_NAME.to_string())
}

const CLIENT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
#[ts(export)]
pub enum Request {
    Ping,
    Status,
    Reload,
    #[serde(rename_all = "camelCase")]
    UndoRun {
        #[ts(type = "number")]
        run_id: i64,
    },
    /// Suspends the rules for `minutes`, or until `Resume`. During a pause: replaces it.
    Pause {
        minutes: Option<u32>,
    },
    Resume,
    /// What to do with the files that arrived during a pause: hand them to the rules, or leave them.
    DecideHeld {
        process: bool,
    },
    /// Cancels the pending system action (answers `Error` « Aucune action système en attente. » if none is).
    CancelPower,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum Response {
    Pong,
    Status(AgentStatus),
    Ok,
    Error { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentStatus {
    pub version: String,
    pub pid: u32,
    /// RFC 3339.
    pub started_at: String,
    #[ts(type = "number")]
    pub active_rules: usize,
    pub watched_folders: Vec<PathBuf>,
    pub pending_power: Option<PendingPower>,
    /// `default` here and below: the UI must read the status of an older agent to replace it.
    #[serde(default)]
    pub pause: Option<PauseInfo>,
    /// Files that arrived during a pause and wait for a decision.
    #[serde(default)]
    #[ts(type = "number")]
    pub held_files: usize,
}

/// The rules are suspended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PauseInfo {
    /// RFC 3339; `None`: until someone resumes.
    pub until: Option<String>,
}

/// The system action whose countdown is running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PendingPower {
    pub mode: PowerMode,
    /// RFC 3339: when the action runs.
    pub at: String,
    pub rule_name: String,
}

#[derive(Debug)]
pub enum IpcError {
    /// No agent is listening (the UI shows « Agent arrêté »).
    Unavailable,
    Timeout,
    Protocol(String),
    Io(io::Error),
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IpcError::Unavailable => write!(f, "L'agent Winflow ne répond pas."),
            IpcError::Timeout => write!(f, "L'agent Winflow met trop de temps à répondre."),
            IpcError::Protocol(m) => write!(f, "Réponse de l'agent illisible : {m}"),
            IpcError::Io(e) => write!(f, "Erreur de communication avec l'agent : {e}"),
        }
    }
}

impl std::error::Error for IpcError {}

impl From<io::Error> for IpcError {
    fn from(e: io::Error) -> Self {
        IpcError::Io(e)
    }
}

/// Sends `req` to the running agent.
pub async fn request(req: &Request) -> Result<Response, IpcError> {
    request_on(&socket_name(), req).await
}

/// Sends `req` to the server listening on `name`; gives up after 2 s.
pub async fn request_on(name: &str, req: &Request) -> Result<Response, IpcError> {
    request_on_with_timeout(name, req, CLIENT_TIMEOUT).await
}

/// Like [`request`], with a caller-chosen timeout (an undo moves files: it can take longer than 2 s).
pub async fn request_with_timeout(req: &Request, timeout: Duration) -> Result<Response, IpcError> {
    request_on_with_timeout(&socket_name(), req, timeout).await
}

async fn request_on_with_timeout(
    name: &str,
    req: &Request,
    timeout: Duration,
) -> Result<Response, IpcError> {
    match tokio::time::timeout(timeout, exchange(name, req)).await {
        Ok(result) => result,
        Err(_) => Err(IpcError::Timeout),
    }
}

async fn exchange(name: &str, req: &Request) -> Result<Response, IpcError> {
    let ns = name.to_ns_name::<GenericNamespaced>()?;
    let stream = Stream::connect(ns).await.map_err(|e| match e.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => IpcError::Unavailable,
        _ => IpcError::Io(e),
    })?;
    let mut writer = &stream;
    let mut line = serde_json::to_string(req).map_err(|e| IpcError::Protocol(e.to_string()))?;
    line.push('\n');
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await?;

    let mut answer = String::new();
    BufReader::new(&stream).read_line(&mut answer).await?;
    serde_json::from_str(answer.trim()).map_err(|e| IpcError::Protocol(e.to_string()))
}

/// A socket bound with [`listen_on`], not answering yet.
pub struct Server(Listener);

/// Binds `name` at once, so that the caller knows it holds the socket before it goes on; [`serve`] answers.
pub fn listen_on(name: &str) -> Result<Server, IpcError> {
    let ns = name.to_ns_name::<GenericNamespaced>()?;
    Ok(Server(ListenerOptions::new().name(ns).create_tokio()?))
}

/// Serves requests on `name` until `shutdown` is cancelled. Each connection is handled in its own task.
pub async fn serve_on<F, Fut>(
    name: &str,
    handler: F,
    shutdown: CancellationToken,
) -> Result<(), IpcError>
where
    F: Fn(Request) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Response> + Send,
{
    serve(listen_on(name)?, handler, shutdown).await
}

/// Serves requests on a bound socket until `shutdown` is cancelled. Each connection is handled in its own task.
pub async fn serve<F, Fut>(
    server: Server,
    handler: F,
    shutdown: CancellationToken,
) -> Result<(), IpcError>
where
    F: Fn(Request) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Response> + Send,
{
    let listener = server.0;
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return Ok(()),
            accepted = listener.accept() => {
                match accepted {
                    Ok(stream) => {
                        let handler = handler.clone();
                        tokio::spawn(async move {
                            let _ = answer(stream, handler).await;
                        });
                    }
                    // A failed accept must not stop the server.
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            }
        }
    }
}

async fn answer<F, Fut>(stream: Stream, handler: F) -> io::Result<()>
where
    F: Fn(Request) -> Fut,
    Fut: Future<Output = Response>,
{
    let mut writer = &stream;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).await?;
    let response = match serde_json::from_str::<Request>(line.trim()) {
        Ok(req) => handler(req).await,
        Err(e) => Response::Error {
            message: format!("Requête invalide : {e}"),
        },
    };
    let mut out = serde_json::to_string(&response).unwrap_or_else(|_| {
        // Invariant: Response always serializes; keep a valid line even if it ever did not.
        r#"{"type":"error","message":"réponse impossible à encoder"}"#.to_string()
    });
    out.push('\n');
    writer.write_all(out.as_bytes()).await?;
    writer.flush().await
}
