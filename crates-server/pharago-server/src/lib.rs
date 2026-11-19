//! pharago remote execution runner.
//!
//! Executes requests with the yaak engines (yaak-http first, gRPC planned)
//! and streams [`execution_core::ExecutionEvent`]s back to the client:
//!
//! - `POST /execute` with an `ExecutionRequest` body → `{"executionId": ...}`
//! - `GET /execute/:id/events` (WebSocket) → one JSON `ExecutionEvent` per
//!   message (replay of events that already happened, then live), closing
//!   after the terminal event (Completed / Cancelled / Failed)

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use execution_core::{
    EventKind, EventLog, ExecutionEvent, ExecutionLocation, ExecutionRequest, HttpRequestSpec,
};
use tokio::sync::{broadcast, mpsc};

/// In-memory registry of running and finished executions. Events stay
/// available for replay until the process exits; this runner keeps no
/// history across restarts.
#[derive(Clone, Default)]
pub struct Registry {
    inner: Arc<Mutex<HashMap<String, ExecutionEntry>>>,
}

struct ExecutionEntry {
    log: EventLog,
    tx: broadcast::Sender<ExecutionEvent>,
}

pub fn router() -> Router {
    Router::new()
        .route("/execute", post(execute))
        .route("/execute/:id/events", get(events_ws))
        .layer(middleware::from_fn(allow_webview_cors))
        .with_state(Registry::default())
}

/// Permissive CORS so the app's webview can call this runner directly (the
/// client integration does its own fetch + WebSocket). The runner binds to
/// 127.0.0.1 only, so cross-origin JS on the same machine is the threat model
/// anyway — shortcut: wildcard CORS is fine until the runner binds beyond
/// localhost.
async fn allow_webview_cors(req: Request, next: Next) -> Response {
    let mut res = if req.method() == Method::OPTIONS {
        StatusCode::OK.into_response()
    } else {
        next.run(req).await
    };
    let headers = res.headers_mut();
    headers.insert(
        HeaderName::from_static("access-control-allow-origin"),
        HeaderValue::from_static("*"),
    );
    headers.insert(
        HeaderName::from_static("access-control-allow-methods"),
        HeaderValue::from_static("POST, GET, OPTIONS"),
    );
    headers.insert(
        HeaderName::from_static("access-control-allow-headers"),
        HeaderValue::from_static("*"),
    );
    res
}

/// The name this runner reports in `Started` events.
fn runner_name() -> String {
    std::env::var("PHARAGO_RUNNER_NAME").unwrap_or_else(|_| "pharago-server".to_string())
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// Appends an event to the execution's log and broadcasts it. Returns false
/// when the execution is unknown or already finished.
fn emit(reg: &Registry, id: &str, kind: EventKind) -> bool {
    let mut inner = reg.inner.lock().unwrap();
    let entry = match inner.get_mut(id) {
        Some(entry) => entry,
        None => return false,
    };
    let ts = now_ms();
    match entry.log.push(kind, ts) {
        Ok(_) => {
            let event = entry.log.events().last().unwrap().clone();
            let _ = entry.tx.send(event);
            true
        }
        Err(_) => false,
    }
}

fn is_terminal(kind: &EventKind) -> bool {
    matches!(kind, EventKind::Completed { .. } | EventKind::Cancelled | EventKind::Failed { .. })
}

async fn execute(
    State(reg): State<Registry>,
    Json(req): Json<ExecutionRequest>,
) -> Result<Json<serde_json::Value>, Response> {
    if matches!(req, ExecutionRequest::Grpc(_)) {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "gRPC remote execution is not implemented yet (REST first)".to_string(),
        )
            .into_response());
    }

    let id = uuid::Uuid::new_v4().to_string();
    let (tx, _) = broadcast::channel(256);
    reg.inner
        .lock()
        .unwrap()
        .insert(id.clone(), ExecutionEntry { log: EventLog::new(id.clone()), tx: tx.clone() });
    tokio::spawn(run_execution(reg.clone(), id.clone(), req));
    Ok(Json(serde_json::json!({ "executionId": id })))
}

async fn run_execution(reg: Registry, id: String, req: ExecutionRequest) {
    let start = Instant::now();
    emit(
        &reg,
        &id,
        EventKind::Started { location: ExecutionLocation::Remote { runner: runner_name() } },
    );

    let ExecutionRequest::Http(spec) = req else {
        emit(&reg, &id, EventKind::Failed { message: "unsupported request kind".to_string() });
        return;
    };

    emit(&reg, &id, EventKind::RequestHeaders { headers: spec.headers.clone() });

    match execute_http(&spec).await {
        Ok((status, payload_json)) => {
            emit(&reg, &id, EventKind::ResponseHeaders { status });
            emit(&reg, &id, EventKind::ResponseMessage { payload_json });
        }
        Err(message) => {
            emit(&reg, &id, EventKind::Failed { message });
            return;
        }
    }

    emit(&reg, &id, EventKind::Completed { duration_ms: start.elapsed().as_millis() as u64 });
}

/// Executes an HTTP request with yaak-http and returns (status, JSON-encoded
/// response body). shortcut: binary bodies are lossy-UTF8 JSON-encoded —
/// upgrade when the client needs binary fidelity.
async fn execute_http(spec: &HttpRequestSpec) -> Result<(u16, String), String> {
    use yaak_http::sender::{HttpSender, ReqwestSender};
    use yaak_http::types::{SendableBody, SendableHttpRequest};

    let sender = ReqwestSender::new().map_err(|e| e.to_string())?;
    let (event_tx, mut event_rx) = mpsc::channel(128);
    let body = spec.body.as_deref().unwrap_or("");
    let sendable = SendableHttpRequest {
        url: spec.url.clone(),
        method: spec.method.clone(),
        headers: spec.headers.clone(),
        body: if body.is_empty() {
            None
        } else {
            Some(SendableBody::Bytes(bytes::Bytes::from(body.to_owned())))
        },
        // Phase-1 default so a hanging target cannot leave an execution
        // without a terminal event; the client will send its own deadline later.
        options: yaak_http::types::SendableHttpRequestOptions {
            timeout: Some(std::time::Duration::from_secs(30)),
            ..Default::default()
        },
    };

    // yaak-http reports its own progress events; drain them so the channel
    // never fills (we derive the ExecutionEvents ourselves)
    let drain = tokio::spawn(async move { while event_rx.recv().await.is_some() {} });

    let send_task = tokio::spawn(async move { sender.send(sendable, event_tx).await });
    let response =
        send_task.await.map_err(|e| format!("engine panicked: {e}"))?.map_err(|e| e.to_string())?;
    let status = response.status;
    let (body_bytes, _stats) = response.bytes().await.map_err(|e| e.to_string())?;
    drain.abort();

    let body_text = String::from_utf8_lossy(&body_bytes);
    let payload_json = serde_json::to_string(body_text.as_ref()).map_err(|e| e.to_string())?;
    Ok((status, payload_json))
}

async fn events_ws(
    State(reg): State<Registry>,
    Path(id): Path<String>,
    ws: WebSocketUpgrade,
) -> Response {
    ws.on_upgrade(move |socket| stream_events(socket, reg, id))
}

async fn stream_events(mut socket: WebSocket, reg: Registry, id: String) {
    let subscription = {
        // Lock guard must not be held across any .await below (future must stay Send)
        let inner = reg.inner.lock().unwrap();
        inner.get(&id).map(|entry| {
            (
                entry.tx.subscribe(),
                entry.log.events().to_vec(),
                entry.log.events().last().is_some_and(|e| is_terminal(&e.kind)),
            )
        })
    };
    let Some((mut rx, replay, already_terminal)) = subscription else {
        // Same wire format as a real ExecutionEvent (snake_case, kind tag)
        let ev = ExecutionEvent {
            execution_id: id.clone(),
            seq: 0,
            timestamp_ms: now_ms(),
            kind: EventKind::Failed { message: "unknown execution id".to_string() },
        };
        let _ = socket.send(Message::Text(serde_json::to_string(&ev).unwrap())).await;
        let _ = socket.send(Message::Close(None)).await;
        return;
    };

    for event in replay {
        let Ok(text) = serde_json::to_string(&event) else {
            return;
        };
        if socket.send(Message::Text(text)).await.is_err() {
            return;
        }
    }
    if already_terminal {
        let _ = socket.send(Message::Close(None)).await;
        return;
    }

    loop {
        match rx.recv().await {
            Ok(event) => {
                let terminal = is_terminal(&event.kind);
                let Ok(text) = serde_json::to_string(&event) else {
                    return;
                };
                if socket.send(Message::Text(text)).await.is_err() {
                    return;
                }
                if terminal {
                    break;
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}
