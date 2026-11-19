//! End-to-end: POST /execute against a local echo server, stream events over
//! the WebSocket, assert order and payload.

use std::time::Duration;

use axum::Json;
use execution_core::{ExecutionRequest, HttpRequestSpec};
use futures_util::StreamExt;
use serde_json::Value;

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
        axum::routing::post(|| async { Json(serde_json::json!({ "hello": "world" })) }),
    ))
    .await;

    // The runner
    let (runner_url, runner_task) = spawn_app(pharago_server::router()).await;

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

#[tokio::test]
async fn grpc_requests_are_rejected_cleanly() {
    let (runner_url, task) = spawn_app(pharago_server::router()).await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{runner_url}/execute"))
        .json(&serde_json::json!({
            "Grpc": {
                "endpoint": "http://localhost:1",
                "service": "s.S",
                "method": "M",
                "metadata": [],
                "message_json": null,
                "deadline_ms": null
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 422);
    assert!(resp.text().await.unwrap().contains("gRPC"));
    task.abort();
}

#[tokio::test]
async fn unknown_execution_id_fails_on_ws() {
    let (runner_url, task) = spawn_app(pharago_server::router()).await;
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
    let (runner_url, task) = spawn_app(pharago_server::router()).await;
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
