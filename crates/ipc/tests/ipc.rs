use interprocess::local_socket::tokio::{prelude::*, Stream};
use interprocess::local_socket::{GenericNamespaced, ToNsName};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;
use winflow_ipc::*;

fn unique_name() -> String {
    format!("winflow-test-{}", uuid::Uuid::new_v4())
}

fn status() -> AgentStatus {
    AgentStatus {
        version: "0.1.0".into(),
        pid: 4242,
        started_at: "2026-03-05T10:00:00Z".into(),
        active_rules: 2,
        watched_folders: vec![std::env::temp_dir().join("entree")],
        pending_power: None,
        pause: None,
        held_files: 0,
    }
}

async fn handler(req: Request) -> Response {
    match req {
        Request::Ping => Response::Pong,
        Request::Status => Response::Status(status()),
        _ => Response::Ok,
    }
}

/// Starts a server and waits until it answers.
async fn start(
    name: &str,
) -> (
    CancellationToken,
    tokio::task::JoinHandle<Result<(), IpcError>>,
) {
    let token = CancellationToken::new();
    let server = tokio::spawn(serve_on(name.to_string().leak(), handler, token.clone()));
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if matches!(request_on(name, &Request::Ping).await, Ok(Response::Pong)) {
            return (token, server);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("server did not start");
}

#[test]
fn wire_format() {
    assert_eq!(
        serde_json::to_string(&Request::Reload).unwrap(),
        r#"{"type":"reload"}"#
    );
    let undo = Request::UndoRun { run_id: 7 };
    let json = serde_json::to_string(&undo).unwrap();
    assert_eq!(json, r#"{"type":"undoRun","runId":7}"#);
    assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), undo);
    assert_eq!(
        serde_json::to_string(&Request::CancelPower).unwrap(),
        r#"{"type":"cancelPower"}"#
    );
    assert_eq!(
        serde_json::to_string(&Response::Pong).unwrap(),
        r#"{"type":"pong"}"#
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_pong() {
    let name = unique_name();
    let (token, _server) = start(&name).await;
    assert_eq!(
        request_on(&name, &Request::Ping).await.unwrap(),
        Response::Pong
    );
    token.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn status_roundtrip() {
    let name = unique_name();
    let (token, _server) = start(&name).await;
    assert_eq!(
        request_on(&name, &Request::Status).await.unwrap(),
        Response::Status(status())
    );
    token.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn no_server_is_unavailable() {
    let started = Instant::now();
    let result = request_on(&unique_name(), &Request::Ping).await;
    assert!(matches!(result, Err(IpcError::Unavailable)), "{result:?}");
    assert!(started.elapsed() < Duration::from_millis(2500));
}

#[tokio::test(flavor = "multi_thread")]
async fn malformed_line_gets_error_response() {
    let name = unique_name();
    let (token, _server) = start(&name).await;
    let stream = Stream::connect(name.as_str().to_ns_name::<GenericNamespaced>().unwrap())
        .await
        .unwrap();
    let mut writer = &stream;
    writer.write_all(b"nope\n").await.unwrap();
    writer.flush().await.unwrap();
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).await.unwrap();
    let response: Response = serde_json::from_str(line.trim()).unwrap();
    assert!(matches!(response, Response::Error { .. }), "{response:?}");
    token.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_stops_server() {
    let name = unique_name();
    let (token, server) = start(&name).await;
    let started = Instant::now();
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), server).await;
    assert!(matches!(result, Ok(Ok(Ok(())))), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn socket_name_follows_the_environment() {
    use winflow_ipc::{socket_name_from, SOCKET_NAME};
    assert_eq!(socket_name_from(None), SOCKET_NAME);
    assert_eq!(socket_name_from(Some("".into())), SOCKET_NAME);
    assert_eq!(socket_name_from(Some("recette".into())), "recette");
}

#[test]
fn the_status_of_an_agent_older_than_the_pause_is_still_read() {
    // Without it the UI could not tell an outdated agent from a stopped one, and would never replace it.
    let old = r#"{"type":"status","version":"0.4.1","pid":1,"startedAt":"","activeRules":0,"watchedFolders":[],"pendingPower":null}"#;
    let Response::Status(status) = serde_json::from_str(old).unwrap() else {
        panic!("not a status");
    };
    assert_eq!((status.pause, status.held_files), (None, 0));
}

#[test]
fn pause_wire_format() {
    for (request, json) in [
        (
            Request::Pause { minutes: Some(15) },
            r#"{"type":"pause","minutes":15}"#,
        ),
        (
            Request::Pause { minutes: None },
            r#"{"type":"pause","minutes":null}"#,
        ),
        (
            Request::DecideHeld { process: true },
            r#"{"type":"decideHeld","process":true}"#,
        ),
    ] {
        assert_eq!(serde_json::to_string(&request).unwrap(), json);
        assert_eq!(serde_json::from_str::<Request>(json).unwrap(), request);
    }
}
