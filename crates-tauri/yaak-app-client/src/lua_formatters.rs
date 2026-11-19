//! The Lua formatter engine: a single background thread running the sandboxed
//! `lua-formatters` engine over response bodies.
//!
//! The engine's Lua state is neither `Send` nor `Sync`, so it lives on a
//! dedicated thread fed by an mpsc channel (same pattern as the viewer-demo
//! reference). The script comes from `PHARAGO_FORMATTERS_LUA` when set,
//! otherwise the embedded pharago default.

use std::env;
use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};

use lua_formatters::Engine;
use serde_json::Value as Json;

/// The embedded default formatter script (from the pharago fundament's
/// apps/viewer-demo): epoch ints → ISO, `_at$` strings → pretty, `_ms`,
/// `*_bytes`.
pub const DEFAULT_FORMATTERS_LUA: &str = include_str!("formatters.lua");

/// The formatter script source: `PHARAGO_FORMATTERS_LUA` when non-empty,
/// else the embedded default.
fn formatter_source() -> String {
    formatter_source_env(env::var("PHARAGO_FORMATTERS_LUA").ok())
}

fn formatter_source_env(env_value: Option<String>) -> String {
    match env_value {
        Some(script) if !script.trim().is_empty() => script,
        _ => DEFAULT_FORMATTERS_LUA.to_string(),
    }
}

enum EngineJob {
    Format {
        field: String,
        value: Json,
        reply: Sender<Option<String>>,
    },
}

/// Sender to the singleton engine thread, started on first use. `None` while
/// the script fails to load (the engine stays off; callers get plain JSON).
fn engine() -> Option<&'static Sender<EngineJob>> {
    static ENGINE: OnceLock<Option<Sender<EngineJob>>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let (job_tx, job_rx) = channel::<EngineJob>();
            let (ready_tx, ready_rx) = channel::<Result<(), String>>();
            std::thread::Builder::new()
                .name("lua-formatters".into())
                .spawn(move || {
                    let engine = match Engine::from_source(&formatter_source()) {
                        Ok(engine) => engine,
                        Err(err) => {
                            let _ = ready_tx.send(Err(err.to_string()));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(()));
                    for job in job_rx {
                        let EngineJob::Format { field, value, reply } = job;
                        let _ = reply.send(engine.format(&field, value));
                    }
                })
                .ok()
                .and_then(|_| match ready_rx.recv() {
                    Ok(Ok(())) => Some(job_tx),
                    Ok(Err(err)) => {
                        log::warn!("Lua formatters failed to load: {err}");
                        None
                    }
                    Err(_) => None,
                })
        })
        .as_ref()
}

/// Formats a single leaf field through the engine thread. `None` when the
/// engine is off, the call timed out, or no formatter matched.
fn format_field(field: &str, value: &Json) -> Option<String> {
    let engine = engine()?;
    let (reply_tx, reply_rx) = channel();
    engine
        .send(EngineJob::Format {
            field: field.to_string(),
            value: value.clone(),
            reply: reply_tx,
        })
        .ok()?;
    // Per-field timeout: a wedged engine thread must not hang the UI forever.
    reply_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .ok()
        .flatten()
}

/// Walks a JSON document, replacing leaf fields (strings/numbers) the engine
/// formats. Structure and unmatched values pass through untouched.
fn format_document(field: &str, value: Json) -> Json {
    match value {
        Json::Object(map) => Json::Object(map.into_iter().map(|(k, v)| {
            let formatted = format_document(&k, v);
            (k, formatted)
        }).collect()),
        Json::Array(items) => Json::Array(
            items
                .into_iter()
                .map(|v| format_document(field, v))
                .collect(),
        ),
        Json::String(_) | Json::Number(_) => {
            match format_field(field, &value) {
                Some(rendered) => Json::String(rendered),
                None => value,
            }
        }
        other => other,
    }
}

/// Applies the Lua formatters to a JSON response body. Returns the input
/// unchanged when it is not JSON, the engine is off, or nothing matched.
pub fn format_json(text: &str) -> String {
    match serde_json::from_str::<Json>(text) {
        Ok(doc) => {
            let formatted = format_document("", doc);
            serde_json::to_string_pretty(&formatted).unwrap_or_else(|_| text.to_string())
        }
        Err(_) => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_nested_epoch_bytes_duration_and_leaves_the_rest() {
        let out = format_json(
            r#"{"id":42,"name":"Ada","created_at":1732026000123,
                "avatar_size_bytes":1536000,"duration_ms":1250,"items":[
                {"id":1,"occurred_at":1732026000}]}"#,
        );
        let doc: Json = serde_json::from_str(&out).unwrap();
        assert_eq!(doc["name"], "Ada");
        assert_eq!(doc["created_at"], "2024-11-19T14:20:00.123Z");
        assert_eq!(doc["avatar_size_bytes"], "1.5 MB");
        assert_eq!(doc["duration_ms"], "1.25 s");
        assert_eq!(doc["items"][0]["occurred_at"], "2024-11-19T14:20:00Z");
    }

    #[test]
    fn invalid_json_returns_input_unchanged() {
        assert_eq!(format_json("not json {"), "not json {");
    }

    #[test]
    fn empty_object_passes_through() {
        assert_eq!(format_json("{}"), "{}");
    }

    #[test]
    fn scalar_leaf_is_left_alone_without_a_field_match() {
        assert_eq!(format_json("42"), "42");
    }

    #[test]
    fn formatter_source_prefers_env_over_embedded() {
        assert_eq!(formatter_source_env(Some("x = 1".to_string())), "x = 1");
        assert_eq!(formatter_source_env(Some("  ".to_string())), DEFAULT_FORMATTERS_LUA);
        assert_eq!(formatter_source_env(None), DEFAULT_FORMATTERS_LUA);
    }
}
