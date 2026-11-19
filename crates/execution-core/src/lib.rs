//! Unified execution event model for request executions (REST and gRPC,
//! local or remote) — foundation for the remote-execution API and UI timelines.

use serde::{Deserialize, Serialize};

/// Where an execution runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ExecutionLocation {
    Local,
    Remote { runner: String },
}

/// Specification of an HTTP (REST) request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HttpRequestSpec {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// Specification of a gRPC request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GrpcRequestSpec {
    pub endpoint: String,
    pub service: String,
    pub method: String,
    pub metadata: Vec<(String, String)>,
    pub message_json: Option<String>,
    pub deadline_ms: Option<u64>,
}

/// The request to execute: HTTP or gRPC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ExecutionRequest {
    Http(HttpRequestSpec),
    Grpc(GrpcRequestSpec),
}

/// What happened at a point during an execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    Started { location: ExecutionLocation },
    RequestHeaders { headers: Vec<(String, String)> },
    RequestMessage { payload_json: String },
    HalfClose,
    ResponseHeaders {
        status: u16,
        /// Response headers as (name, value) pairs. `serde(default)` keeps old
        /// events (emitted without headers) deserializable on the wire.
        #[serde(default)]
        headers: Vec<(String, String)>,
    },
    ResponseMessage { payload_json: String },
    Trailers { items: Vec<(String, String)> },
    Completed { duration_ms: u64 },
    Cancelled,
    Failed { message: String },
}

/// A single timestamped, sequence-numbered event of an execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionEvent {
    pub execution_id: String,
    pub seq: u64,
    pub timestamp_ms: u64,
    #[serde(flatten)]
    pub kind: EventKind,
}

/// Error returned when `EventLog::push` violates ordering rules.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum EventOrderError {
    #[error("the first event must be Started, got {0:?}")]
    FirstEventNotStarted(EventKind),
    #[error("only one Started event is allowed per execution")]
    DuplicateStarted,
    #[error("execution already finished ({0}); no further events allowed")]
    AlreadyFinished(&'static str),
}

/// Ordered event log for one execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventLog {
    execution_id: String,
    events: Vec<ExecutionEvent>,
}

/// Marker string for the terminal-event check in `push`.
const TERMINAL_EVENT: &str = "Completed, Cancelled or Failed";

impl EventLog {
    pub fn new(execution_id: impl Into<String>) -> EventLog {
        EventLog {
            execution_id: execution_id.into(),
            events: Vec::new(),
        }
    }

    /// Appends an event, assigning the next sequence number (starting at 1).
    /// Returns the assigned seq on success.
    pub fn push(&mut self, kind: EventKind, timestamp_ms: u64) -> Result<u64, EventOrderError> {
        let terminal = matches!(
            self.events.last().map(|e| &e.kind),
            Some(EventKind::Completed { .. })
                | Some(EventKind::Cancelled)
                | Some(EventKind::Failed { .. })
        );
        if terminal {
            return Err(EventOrderError::AlreadyFinished(TERMINAL_EVENT));
        }
        let is_started = matches!(kind, EventKind::Started { .. });
        if self.events.is_empty() {
            if !is_started {
                return Err(EventOrderError::FirstEventNotStarted(kind));
            }
        } else if is_started {
            return Err(EventOrderError::DuplicateStarted);
        }
        let seq = self.events.len() as u64 + 1;
        self.events.push(ExecutionEvent {
            execution_id: self.execution_id.clone(),
            seq,
            timestamp_ms,
            kind,
        });
        Ok(seq)
    }

    pub fn events(&self) -> &[ExecutionEvent] {
        &self.events
    }

    pub fn execution_id(&self) -> &str {
        &self.execution_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local() -> EventKind {
        EventKind::Started {
            location: ExecutionLocation::Local,
        }
    }

    #[test]
    fn happy_rest_path() {
        let mut log = EventLog::new("exec-1");
        assert_eq!(log.push(local(), 0).unwrap(), 1);
        assert_eq!(
            log.push(
                EventKind::RequestHeaders {
                    headers: vec![("accept".into(), "application/json".into())]
                },
                5
            )
            .unwrap(),
            2
        );
        assert_eq!(
            log.push(
                EventKind::ResponseHeaders { status: 200, headers: vec![] },
                10,
            )
            .unwrap(),
            3
        );
        assert_eq!(
            log.push(EventKind::Completed { duration_ms: 12 }, 12)
                .unwrap(),
            4
        );
        assert_eq!(log.events().len(), 4);
        assert_eq!(log.execution_id(), "exec-1");
    }

    #[test]
    fn happy_grpc_streaming_path() {
        let mut log = EventLog::new("exec-2");
        log.push(local(), 0).unwrap();
        log.push(EventKind::RequestHeaders { headers: vec![] }, 1)
            .unwrap();
        log.push(
            EventKind::RequestMessage {
                payload_json: "{}".into(),
            },
            2,
        )
        .unwrap();
        log.push(
            EventKind::RequestMessage {
                payload_json: "{}".into(),
            },
            3,
        )
        .unwrap();
        log.push(EventKind::HalfClose, 4).unwrap();
        log.push(
            EventKind::ResponseHeaders { status: 200, headers: vec![] },
            5,
        )
        .unwrap();
        log.push(
            EventKind::ResponseMessage {
                payload_json: "{}".into(),
            },
            6,
        )
        .unwrap();
        log.push(
            EventKind::Trailers {
                items: vec![("grpc-status".into(), "0".into())],
            },
            7,
        )
        .unwrap();
        log.push(EventKind::Completed { duration_ms: 8 }, 8)
            .unwrap();
        assert_eq!(log.events().len(), 9);
    }

    #[test]
    fn response_headers_default_keeps_old_wire_format() {
        // Events emitted before the headers field existed must deserialize
        #[derive(serde::Deserialize)]
        struct Wire {
            #[serde(flatten)]
            kind: EventKind,
        }
        let wire: Wire =
            serde_json::from_str(r#"{"kind": "response_headers", "status": 200}"#).unwrap();
        assert_eq!(
            wire.kind,
            EventKind::ResponseHeaders {
                status: 200,
                headers: vec![]
            }
        );
    }

    #[test]
    fn first_event_must_be_started() {
        let mut log = EventLog::new("exec-3");
        let err = log.push(EventKind::Cancelled, 0).unwrap_err();
        assert_eq!(
            err,
            EventOrderError::FirstEventNotStarted(EventKind::Cancelled)
        );
        assert!(log.events().is_empty());
    }

    #[test]
    fn duplicate_started_rejected() {
        let mut log = EventLog::new("exec-4");
        log.push(local(), 0).unwrap();
        assert!(matches!(
            log.push(local(), 1),
            Err(EventOrderError::DuplicateStarted)
        ));
    }

    #[test]
    fn no_event_after_completed() {
        let mut log = EventLog::new("exec-5");
        log.push(local(), 0).unwrap();
        log.push(EventKind::Completed { duration_ms: 5 }, 5)
            .unwrap();
        let err = log
            .push(
                EventKind::Failed {
                    message: "late".into(),
                },
                6,
            )
            .unwrap_err();
        assert!(matches!(err, EventOrderError::AlreadyFinished(_)));
    }

    #[test]
    fn serde_json_roundtrip_with_tag_names() {
        let mut log = EventLog::new("exec-6");
        log.push(local(), 0).unwrap();
        log.push(
            EventKind::RequestMessage {
                payload_json: "{\"a\":1}".into(),
            },
            1,
        )
        .unwrap();
        log.push(EventKind::Trailers { items: vec![] }, 2).unwrap();
        log.push(EventKind::Cancelled, 3).unwrap();

        let json = serde_json::to_string(&log).unwrap();
        assert!(json.contains(r#""kind":"started""#));
        assert!(json.contains(r#""kind":"request_message""#));
        assert!(json.contains(r#""kind":"trailers""#));
        assert!(json.contains(r#""kind":"cancelled""#));

        let back: EventLog = serde_json::from_str(&json).unwrap();
        assert_eq!(back, log);
    }

    #[test]
    fn seq_is_monotonic_and_timestamps_are_free() {
        let mut log = EventLog::new("exec-7");
        log.push(local(), 100).unwrap();
        log.push(EventKind::HalfClose, 50).unwrap();
        log.push(EventKind::Cancelled, 70).unwrap();
        let seqs: Vec<u64> = log.events().iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![1, 2, 3]);
        let timestamps: Vec<u64> = log.events().iter().map(|e| e.timestamp_ms).collect();
        assert_eq!(timestamps, vec![100, 50, 70]);
    }
}
