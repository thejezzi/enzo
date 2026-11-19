//! End-to-end: POST /execute against a local echo server, stream events over
//! the WebSocket, assert order and payload. Runs with auth disabled
//! (AuthConfig::disabled) — the auth layer itself is covered by
//! auth_integration.rs.

use std::time::Duration;

use execution_core::{ExecutionRequest, GrpcRequestSpec, HttpRequestSpec};
use futures_util::StreamExt;
use serde_json::Value;

mod grpc_test_server;

async fn spawn_app(app: axum::Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), handle)
}

#[tokio::test]
async fn http_execution_streams_ordered_events() {
    // Target server the runner will execute against
    let (target_url, target_task) = spawn_app(axum::Router::new().route(
        "/hello",
        axum::routing::post(|| async {
            axum::response::Response::builder()
                .header("x-pharago-echo", "custom-value-1")
                .header("Content-Type", "application/json")
                .body(axum::body::Body::from(r#"{"hello":"world"}"#))
                .unwrap()
        }),
    ))
    .await;

    // The runner
    let (runner_url, runner_task) =
        spawn_app(pharago_server::router_with_auth(pharago_server::AuthConfig::disabled()).await)
            .await;

    // POST /execute
    let client = reqwest::Client::new();
    let req = ExecutionRequest::Http(HttpRequestSpec {
        url: format!("{target_url}/hello"),
        method: "POST".into(),
        headers: vec![("content-type".into(), "application/json".into())],
        body: Some(r#"{"ping":1}"#.into()),
    });
    let resp = client.post(format!("{runner_url}/execute")).json(&req).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let execution_id =
        resp.json::<Value>().await.unwrap()["executionId"].as_str().unwrap().to_string();

    // Subscribe to the event stream
    let (ws, _resp) = tokio_tungstenite::connect_async(format!(
        "{}/{}/{}/events",
        runner_url.replace("http", "ws"),
        "execute",
        execution_id
    ))
    .await
    .unwrap();
    let (mut write, mut read) = ws.split();
    let _ = &mut write;

    let mut events = Vec::new();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), read.next())
            .await
            .expect("timed out waiting for event")
            .unwrap()
            .unwrap();
        match msg {
            tokio_tungstenite::tungstenite::Message::Text(text) => {
                let event: Value = serde_json::from_str(&text).unwrap();
                let terminal = matches!(
                    event["kind"].as_str(),
                    Some("completed") | Some("failed") | Some("cancelled")
                );
                events.push(event);
                if terminal {
                    break;
                }
            }
            tokio_tungstenite::tungstenite::Message::Close(_) => break,
            _ => {}
        }
    }

    let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        vec![
            "started",
            "request_headers",
            "response_headers",
            "response_message",
            "completed"
        ],
        "event order: {events:?}"
    );
    assert_eq!(events[0]["kind"], "started");
    assert_eq!(events[0]["location"]["Remote"]["runner"], "pharago-server");
    assert_eq!(events[2]["status"], 200);
    let resp_headers = events[2]["headers"].as_array().expect("response_headers carries headers");
    assert!(
        resp_headers.iter().any(|h| h[0] == "x-pharago-echo" && h[1] == "custom-value-1"),
        "custom response header flows through: {resp_headers:?}"
    );
    assert!(
        resp_headers.iter().any(|h| h[0].as_str().unwrap().to_lowercase() == "content-type"),
        "content-type present: {resp_headers:?}"
    );
    assert!(
        events[3]["payloadJson"].is_null(), // snake_case on the wire
        "events use snake_case: {:?}",
        events[3]
    );
    assert_eq!(
        events[3]["payload_json"], r#""{\"hello\":\"world\"}""#,
        "payload_json is the JSON-encoded body string"
    );
    assert!(events[4]["duration_ms"].as_u64().is_some());

    // Seq numbers are 1..=n
    let seqs: Vec<u64> = events.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert_eq!(seqs, vec![1, 2, 3, 4, 5]);

    // Connecting AFTER the terminal event: full replay, then immediate close
    let (ws2, _) = tokio_tungstenite::connect_async(format!(
        "{}/execute/{execution_id}/events",
        runner_url.replace("http", "ws")
    ))
    .await
    .unwrap();
    let (_, mut read2) = ws2.split();
    let mut replayed: Vec<String> = Vec::new();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), read2.next())
            .await
            .expect("timed out waiting for replay")
            .unwrap()
            .unwrap();
        match msg {
            tokio_tungstenite::tungstenite::Message::Text(text) => {
                replayed.push(
                    serde_json::from_str::<Value>(&text).unwrap()["kind"]
                        .as_str()
                        .unwrap()
                        .to_string(),
                );
            }
            tokio_tungstenite::tungstenite::Message::Close(_) => break,
            _ => {}
        }
    }
    assert_eq!(
        replayed,
        vec![
            "started",
            "request_headers",
            "response_headers",
            "response_message",
            "completed"
        ],
        "replay after terminal: {replayed:?}"
    );

    target_task.abort();
    runner_task.abort();
}

/// Starts a gRPC execution and collects all events from the WS stream until
/// the terminal event (or timeout). Returns (kinds, events).
async fn run_grpc_and_collect(
    runner_url: &str,
    spec: GrpcRequestSpec,
) -> (Vec<String>, Vec<Value>) {
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{runner_url}/execute"))
        .json(&ExecutionRequest::Grpc(spec))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "gRPC executions are accepted");
    let execution_id =
        resp.json::<Value>().await.unwrap()["executionId"].as_str().unwrap().to_string();

    let (ws, _) = tokio_tungstenite::connect_async(format!(
        "{}/execute/{execution_id}/events",
        runner_url.replace("http", "ws")
    ))
    .await
    .unwrap();
    let (_, mut read) = ws.split();
    let mut events = Vec::new();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), read.next())
            .await
            .expect("timed out waiting for event")
            .unwrap()
            .unwrap();
        match msg {
            tokio_tungstenite::tungstenite::Message::Text(text) => {
                let event: Value = serde_json::from_str(&text).unwrap();
                let terminal = matches!(
                    event["kind"].as_str(),
                    Some("completed") | Some("failed") | Some("cancelled")
                );
                events.push(event);
                if terminal {
                    break;
                }
            }
            tokio_tungstenite::tungstenite::Message::Close(_) => break,
            _ => {}
        }
    }
    let kinds = events.iter().map(|e| e["kind"].as_str().unwrap().to_string()).collect();
    (kinds, events)
}

fn grpc_spec(
    endpoint: String,
    method: &str,
    message: Option<String>,
    deadline_ms: Option<u64>,
) -> GrpcRequestSpec {
    GrpcRequestSpec {
        endpoint,
        service: "test.v1.Echo".into(),
        method: method.into(),
        metadata: vec![("x-test".into(), "b2".into())],
        message_json: message,
        deadline_ms,
    }
}

#[tokio::test]
async fn grpc_unary_execution_streams_full_event_sequence() {
    let server = grpc_test_server::spawn().await;
    let (runner_url, task) =
        spawn_app(pharago_server::router_with_auth(pharago_server::AuthConfig::disabled()).await)
            .await;

    let (kinds, events) = run_grpc_and_collect(
        &runner_url,
        grpc_spec(
            server.addr.clone(),
            "Unary",
            Some(grpc_test_server::echo_request_json("hello grpc")),
            None,
        ),
    )
    .await;

    assert_eq!(
        kinds,
        vec![
            "started",
            "request_headers",
            "request_message",
            "response_headers",
            "response_message",
            "trailers",
            "completed"
        ],
        "events: {events:?}"
    );
    assert_eq!(events[0]["location"]["Remote"]["runner"], "pharago-server");
    assert_eq!(events[1]["headers"][0][0], "x-test");
    assert_eq!(events[2]["payload_json"], r#"{"text":"hello grpc"}"#);
    assert_eq!(events[3]["status"], 200);
    // The echoed payload is the JSON-serialized DynamicMessage
    assert!(
        events[4]["payload_json"].as_str().unwrap().contains("hello grpc"),
        "response payload: {:?}",
        events[4]
    );
    // Trailers carry the OK grpc-status
    let trailers = &events[5]["items"];
    assert!(
        trailers.as_array().unwrap().iter().any(|t| t[0] == "grpc-status" && t[1] == "0"),
        "trailers: {trailers:?}"
    );
    assert!(events[6]["duration_ms"].as_u64().is_some());

    task.abort();
}

#[tokio::test]
async fn grpc_server_streaming_emits_multiple_response_messages() {
    let server = grpc_test_server::spawn().await;
    let (runner_url, task) =
        spawn_app(pharago_server::router_with_auth(pharago_server::AuthConfig::disabled()).await)
            .await;

    let (kinds, events) = run_grpc_and_collect(
        &runner_url,
        grpc_spec(
            server.addr.clone(),
            "ServerStream",
            Some(grpc_test_server::echo_request_json("stream me")),
            None,
        ),
    )
    .await;

    assert_eq!(
        kinds,
        vec![
            "started",
            "request_headers",
            "request_message",
            "response_headers",
            "response_message",
            "response_message",
            "response_message",
            "trailers",
            "completed"
        ],
        "events: {events:?}"
    );
    // Each streamed message is distinct (index field 0, 1, 2)
    for (i, event) in events[4..7].iter().enumerate() {
        let payload = event["payload_json"].as_str().unwrap();
        assert!(payload.contains("stream me"), "payload: {payload}");
        assert!(payload.contains(&format!("\"index\": {i}")), "payload: {payload}");
    }

    task.abort();
}

#[tokio::test]
async fn grpc_unknown_method_fails_cleanly() {
    let server = grpc_test_server::spawn().await;
    let (runner_url, task) =
        spawn_app(pharago_server::router_with_auth(pharago_server::AuthConfig::disabled()).await)
            .await;

    let (kinds, events) = run_grpc_and_collect(
        &runner_url,
        grpc_spec(server.addr.clone(), "DoesNotExist", Some("{}".into()), None),
    )
    .await;

    assert_eq!(kinds, vec!["started", "request_headers", "failed"], "events: {events:?}");
    let message = events[2]["message"].as_str().unwrap();
    assert!(message.contains("DoesNotExist"), "message: {message}");

    task.abort();
}

#[tokio::test]
async fn grpc_deadline_exceeded_fails() {
    let server = grpc_test_server::spawn().await;
    let (runner_url, task) =
        spawn_app(pharago_server::router_with_auth(pharago_server::AuthConfig::disabled()).await)
            .await;

    let (kinds, events) = run_grpc_and_collect(
        &runner_url,
        grpc_spec(server.addr.clone(), "Slow", Some("{}".into()), Some(300)),
    )
    .await;

    assert_eq!(
        kinds,
        vec!["started", "request_headers", "request_message", "failed"],
        "events: {events:?}"
    );
    let message = events[3]["message"].as_str().unwrap();
    assert!(message.contains("deadline"), "message: {message}");

    task.abort();
}

#[tokio::test]
async fn grpc_unavailable_endpoint_fails() {
    let (runner_url, task) =
        spawn_app(pharago_server::router_with_auth(pharago_server::AuthConfig::disabled()).await)
            .await;

    // Nothing listens on port 1
    let (kinds, events) = run_grpc_and_collect(
        &runner_url,
        grpc_spec("http://127.0.0.1:1".to_string(), "Unary", Some("{}".into()), None),
    )
    .await;

    assert_eq!(kinds, vec!["started", "request_headers", "failed"], "events: {events:?}");
    let message = events[2]["message"].as_str().unwrap();
    assert!(!message.is_empty(), "failure message: {message}");

    task.abort();
}

#[tokio::test]
async fn unknown_execution_id_fails_on_ws() {
    let (runner_url, task) =
        spawn_app(pharago_server::router_with_auth(pharago_server::AuthConfig::disabled()).await)
            .await;
    let (ws, _) = tokio_tungstenite::connect_async(format!(
        "{}/execute/does-not-exist/events",
        runner_url.replace("http", "ws")
    ))
    .await
    .unwrap();
    let (_, mut read) = ws.split();
    let msg =
        tokio::time::timeout(Duration::from_secs(5), read.next()).await.unwrap().unwrap().unwrap();
    let text = match msg {
        tokio_tungstenite::tungstenite::Message::Text(t) => t,
        other => panic!("expected text, got {other:?}"),
    };
    let parsed: Value = serde_json::from_str(text.as_str()).unwrap();
    assert_eq!(parsed["kind"], "failed");
    assert!(parsed["message"].as_str().unwrap().contains("unknown"));
    // Synthetic event must use the same snake_case wire format as real events
    assert_eq!(parsed["execution_id"], "does-not-exist");
    assert!(parsed["timestamp_ms"].as_u64().is_some());
    task.abort();
}

#[tokio::test]
async fn failed_targets_produce_failed_event() {
    // Nothing listens on port 1
    let (runner_url, task) =
        spawn_app(pharago_server::router_with_auth(pharago_server::AuthConfig::disabled()).await)
            .await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{runner_url}/execute"))
        .json(&ExecutionRequest::Http(HttpRequestSpec {
            url: "http://127.0.0.1:1/nope".into(),
            method: "GET".into(),
            headers: vec![],
            body: None,
        }))
        .send()
        .await
        .unwrap();
    let execution_id =
        resp.json::<Value>().await.unwrap()["executionId"].as_str().unwrap().to_string();

    let (ws, _) = tokio_tungstenite::connect_async(format!(
        "{}/execute/{execution_id}/events",
        runner_url.replace("http", "ws")
    ))
    .await
    .unwrap();
    let (_, mut read) = ws.split();
    let last: Value = loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), read.next())
            .await
            .expect("timed out")
            .unwrap()
            .unwrap();
        if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
            let event: Value = serde_json::from_str(&text).unwrap();
            if matches!(
                event["kind"].as_str(),
                Some("completed") | Some("failed") | Some("cancelled")
            ) {
                break event;
            }
        }
    };
    assert_eq!(last["kind"], "failed");
    assert!(last["message"].as_str().is_some());
    task.abort();
}
