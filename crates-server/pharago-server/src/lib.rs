//! pharago remote execution runner.
//!
//! Executes requests with the yaak engines (HTTP and gRPC via server reflection)
//! and streams [`execution_core::ExecutionEvent`]s back to the client:
//!
//! - `POST /execute` with an `ExecutionRequest` body → `{"executionId": ...}`
//! - `GET /execute/:id/events` (WebSocket) → one JSON `ExecutionEvent` per
//!   message (replay of events that already happened, then live), closing
//!   after the terminal event (Completed / Cancelled / Failed)
//!
//! When auth is enabled (default; `PHARAGO_AUTH=0` turns it off) all routes
//! require a session token; see [`auth`].

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use execution_core::{
    EventKind, EventLog, ExecutionEvent, ExecutionLocation, ExecutionRequest, GrpcRequestSpec,
    HttpRequestSpec,
};
use tokio::sync::{broadcast, mpsc};
use yaak_grpc::KeyAndValueRef::{Ascii, Binary};
use yaak_grpc::manager::GrpcHandle;

pub mod auth;
pub mod test_grpc;

pub use auth::{AuthConfig, AuthDbSource, router_with_auth};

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

/// The router as configured by the environment (`PHARAGO_AUTH`,
/// `PHARAGO_AUTH_DB`, `PHARAGO_OIDC_ISSUER`, ...). See [`AuthConfig::from_env`].
pub async fn router() -> Router {
    auth::router_with_auth(AuthConfig::from_env()).await
}

/// Router with explicit auth configuration (tests).
/// client integration does its own fetch + WebSocket). The runner binds to
/// 127.0.0.1 only, so cross-origin JS on the same machine is the threat model
/// anyway — shortcut: wildcard CORS is fine until the runner binds beyond
/// localhost.
pub(crate) async fn allow_webview_cors(req: Request, next: Next) -> Response {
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

pub(crate) async fn execute(
    State(reg): State<Registry>,
    Json(req): Json<ExecutionRequest>,
) -> Result<Json<serde_json::Value>, Response> {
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

    match req {
        ExecutionRequest::Http(spec) => run_http(reg, id, spec, start).await,
        ExecutionRequest::Grpc(spec) => run_grpc(reg, id, spec, start).await,
    }
}

async fn run_http(reg: Registry, id: String, spec: HttpRequestSpec, start: Instant) {
    emit(&reg, &id, EventKind::RequestHeaders { headers: spec.headers.clone() });

    match execute_http(&spec).await {
        Ok((status, headers, payload_json)) => {
            emit(&reg, &id, EventKind::ResponseHeaders { status, headers });
            emit(&reg, &id, EventKind::ResponseMessage { payload_json });
        }
        Err(message) => {
            emit(&reg, &id, EventKind::Failed { message });
            return;
        }
    }

    emit(&reg, &id, EventKind::Completed { duration_ms: start.elapsed().as_millis() as u64 });
}

/// Default so a hanging target cannot leave an execution without a terminal
/// event; the client can send its own deadline via `deadline_ms`.
const GRPC_DEFAULT_DEADLINE_MS: u64 = 30_000;

async fn run_grpc(reg: Registry, id: String, spec: GrpcRequestSpec, start: Instant) {
    emit(&reg, &id, EventKind::RequestHeaders { headers: spec.metadata.clone() });

    let deadline_ms = spec.deadline_ms.unwrap_or(GRPC_DEFAULT_DEADLINE_MS);
    match tokio::time::timeout(Duration::from_millis(deadline_ms), execute_grpc(&reg, &id, &spec))
        .await
    {
        Ok(Ok(())) => {
            emit(
                &reg,
                &id,
                EventKind::Completed { duration_ms: start.elapsed().as_millis() as u64 },
            );
        }
        Ok(Err(message)) => {
            emit(&reg, &id, EventKind::Failed { message });
        }
        Err(_) => {
            emit(
                &reg,
                &id,
                EventKind::Failed {
                    message: format!("gRPC request exceeded its deadline of {deadline_ms}ms"),
                },
            );
        }
    }
}

/// Executes a gRPC request with yaak-grpc, emitting RequestMessage / Response
/// events along the way. Returns Err with a human-readable message for the
/// Failed event.
///
/// shortcut: only server reflection (no proto files) and unary +
/// server-streaming methods are supported — client-streaming and bidi methods
/// fail with a clean error until the remote API carries messages.
async fn execute_grpc(reg: &Registry, id: &str, spec: &GrpcRequestSpec) -> Result<(), String> {
    let metadata: BTreeMap<String, String> = spec.metadata.iter().cloned().collect();
    // Reflection-only: the GrpcConfig paths are only used when compiling proto
    // files, which the remote-execution spec does not carry.
    let mut handle = GrpcHandle::new(yaak_grpc::GrpcConfig {
        protoc_include_dir: PathBuf::new(),
        protoc_bin_path: PathBuf::new(),
    });
    // request_message_size 0 maps to "no limit" inside yaak-grpc; the spec has
    // no size knob yet.
    let connection = handle
        .connect(id, &spec.endpoint, &Vec::new(), &metadata, true, None, 0)
        .await
        .map_err(|e| e.to_string())?;

    let method = connection
        .method(&spec.service, &spec.method)
        .await
        .map_err(|e| format!("gRPC method {}.{} not found: {}", spec.service, spec.method, e))?;

    if method.is_client_streaming() {
        return Err(format!(
            "gRPC method {}.{} is client-streaming; remote execution currently supports unary and server-streaming methods only",
            spec.service, spec.method
        ));
    }

    let message_json = spec.message_json.clone().unwrap_or_else(|| "{}".to_string());

    emit(reg, id, EventKind::RequestMessage { payload_json: message_json.clone() });

    if method.is_server_streaming() {
        let response = connection
            .server_streaming(&spec.service, &spec.method, &message_json, &metadata)
            .await
            .map_err(grpc_failure_message)?;
        // shortcut: tonic response metadata is not threaded through yaak-grpc yet —
        // headers stay empty until then
        emit(reg, id, EventKind::ResponseHeaders { status: 200, headers: Vec::new() });

        let mut stream = response.into_inner();
        loop {
            match stream.message().await {
                Ok(Some(message)) => {
                    let payload_json = yaak_grpc::message_to_json(&message)?;
                    emit(reg, id, EventKind::ResponseMessage { payload_json });
                }
                Ok(None) => {
                    let trailers = stream
                        .trailers()
                        .await
                        .map_err(|s| grpc_status_message(&s))?
                        .unwrap_or_default();
                    emit(reg, id, EventKind::Trailers { items: metadata_to_items(trailers) });
                    return Ok(());
                }
                Err(status) => return Err(grpc_status_message(&status)),
            }
        }
    } else {
        let response = connection
            .unary(&spec.service, &spec.method, &message_json, &metadata, None)
            .await
            .map_err(grpc_failure_message)?;
        emit(reg, id, EventKind::ResponseHeaders { status: 200, headers: Vec::new() });

        let payload_json = yaak_grpc::message_to_json(&response.into_inner())?;
        emit(reg, id, EventKind::ResponseMessage { payload_json });
        emit(
            reg,
            id,
            EventKind::Trailers { items: vec![("grpc-status".to_string(), "0".to_string())] },
        );
        Ok(())
    }
}

/// Turns a yaak-grpc error (transport, reflection, or a terminal gRPC status)
/// into a human-readable Failed message.
fn grpc_failure_message(err: yaak_grpc::error::Error) -> String {
    use yaak_grpc::error::Error as GrpcError;
    match err {
        GrpcError::GrpcStreamError(e) => match e.status {
            Some(status) => grpc_status_message(&status),
            None => e.message,
        },
        GrpcError::TonicError(status) => grpc_status_message(&status),
        other => other.to_string(),
    }
}

fn grpc_status_message(status: &tonic::Status) -> String {
    let code = status.code();
    let message = status.message();
    if message.is_empty() {
        format!("gRPC error {code}")
    } else {
        format!("gRPC error {code}: {message}")
    }
}

fn metadata_to_items(metadata: yaak_grpc::MetadataMap) -> Vec<(String, String)> {
    let mut items = Vec::new();
    for entry in metadata.iter() {
        match entry {
            Ascii(k, v) => items.push((k.to_string(), v.to_str().unwrap_or_default().to_string())),
            Binary(k, v) => items.push((k.to_string(), format!("{:?}", v))),
        }
    }
    items
}

/// Executes an HTTP request with yaak-http and returns (status, JSON-encoded
/// response body). shortcut: binary bodies are lossy-UTF8 JSON-encoded —
/// upgrade when the client needs binary fidelity.
async fn execute_http(
    spec: &HttpRequestSpec,
) -> Result<(u16, Vec<(String, String)>, String), String> {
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
    let mut response =
        send_task.await.map_err(|e| format!("engine panicked: {e}"))?.map_err(|e| e.to_string())?;
    let status = response.status;
    let headers = std::mem::take(&mut response.headers);
    let (body_bytes, _stats) = response.bytes().await.map_err(|e| e.to_string())?;
    drain.abort();

    let body_text = String::from_utf8_lossy(&body_bytes);
    let payload_json = serde_json::to_string(body_text.as_ref()).map_err(|e| e.to_string())?;
    Ok((status, headers, payload_json))
}

pub(crate) async fn events_ws(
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
