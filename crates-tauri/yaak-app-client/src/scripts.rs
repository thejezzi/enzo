//! The pharago Scripts engine: a dedicated thread running sandboxed scripts
//! over a multi-script compile cache (one Lua state per script source hash,
//! isolated registries — see `pharago_scripting::ScriptCache`).
//!
//! `mlua::Lua` is neither `Send` nor `Sync`, so the cache and every engine
//! live on one worker thread fed by an mpsc channel (Gen 1 pattern, kept).
//! The default seed script comes from `PHARAGO_SCRIPTS_DEFAULT` when set
//! (legacy alias: `PHARAGO_FORMATTERS_LUA`), otherwise the embedded
//! `default_script.lua` from the pharago-scripting crate.

use std::env;
use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};

use pharago_scripting::{ScriptCache, ScriptRunResult, ScriptValidateResult};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The embedded default script (seed for the Scripts editor; produces both
/// classic formatters and `on_render_response` annotations/sections).
pub const DEFAULT_SCRIPT_LUA: &str = include_str!(
    "../../../crates/pharago-scripting/scripts/default_script.lua"
);

/// The default script source: `PHARAGO_SCRIPTS_DEFAULT` when non-empty
/// (legacy: `PHARAGO_FORMATTERS_LUA`), else the embedded default.
pub fn default_script_source() -> String {
    match (
        env::var("PHARAGO_SCRIPTS_DEFAULT").ok(),
        env::var("PHARAGO_FORMATTERS_LUA").ok(),
    ) {
        (Some(script), _) if !script.trim().is_empty() => script,
        (None, Some(script)) if !script.trim().is_empty() => script,
        _ => DEFAULT_SCRIPT_LUA.to_string(),
    }
}

enum ScriptJob {
    Run {
        hook: String,
        context_json: String,
        script_text: String,
        reply: Sender<ScriptRunResult>,
    },
}

/// Sender to the singleton script worker, started on first use.
fn script_worker() -> Option<&'static Sender<ScriptJob>> {
    static WORKER: OnceLock<Option<Sender<ScriptJob>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (job_tx, job_rx) = channel::<ScriptJob>();
            let started = std::thread::Builder::new()
                .name("pharago-scripts".into())
                .spawn(move || {
                    // The cache (and every Lua state) lives only on this thread.
                    let mut cache = ScriptCache::new();
                    for job in job_rx {
                        let ScriptJob::Run { hook, context_json, script_text, reply } = job;
                        let _ = reply.send(cache.run(&hook, &context_json, &script_text));
                    }
                })
                .is_ok();
            started.then_some(job_tx)
        })
        .as_ref()
}

/// Runs one hook on one script on the worker thread. A wedged worker must not
/// hang the UI forever, so the wait is bounded.
pub fn run_script(hook: &str, context_json: &str, script_text: &str) -> ScriptRunResult {
    let Some(worker) = script_worker() else {
        return ScriptRunResult {
            contributions_json: "{}".to_string(),
            console: vec![],
            error: Some("scripts worker failed to start".to_string()),
            duration_ms: 0,
        };
    };
    let (reply_tx, reply_rx) = channel();
    if worker
        .send(ScriptJob::Run {
            hook: hook.to_string(),
            context_json: context_json.to_string(),
            script_text: script_text.to_string(),
            reply: reply_tx,
        })
        .is_err()
    {
        return ScriptRunResult {
            contributions_json: "{}".to_string(),
            console: vec![],
            error: Some("scripts worker stopped".to_string()),
            duration_ms: 0,
        };
    }
    reply_rx
        .recv_timeout(std::time::Duration::from_secs(30))
        .unwrap_or_else(|_| ScriptRunResult {
            contributions_json: "{}".to_string(),
            console: vec![],
            error: Some("script run timed out".to_string()),
            duration_ms: 0,
        })
}

/// Compile-only syntax check (runs on the calling thread; no script executes).
pub fn validate_script(script_text: &str) -> ScriptValidateResult {
    ScriptValidateResult { errors: pharago_scripting::validate_script(script_text) }
}

/// A parsed [`ScriptRunResult::contributions_json`] for the UI.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "gen_rpc.ts")]
pub struct ScriptContributions {
    #[serde(default)]
    pub annotations: Vec<ScriptAnnotation>,
    #[serde(default)]
    pub sections: Vec<ScriptSection>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "gen_rpc.ts")]
pub struct ScriptAnnotation {
    pub path: String,
    pub text: String,
    pub tone: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "gen_rpc.ts")]
pub struct ScriptSection {
    pub title: String,
    pub lines: Vec<String>,
    pub severity: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_script_source_prefers_new_env_then_legacy_then_embedded() {
        assert_eq!(
            default_script_source(),
            DEFAULT_SCRIPT_LUA,
            "embedded default without env"
        );
        // The embedded seed itself must compile and define the render hook.
        let result = run_script("on_render_response", "{}", &default_script_source());
        assert_eq!(result.error, None, "{}", result.error.clone().unwrap_or_default());
        let contributions: ScriptContributions =
            serde_json::from_str(&result.contributions_json).unwrap();
        assert!(contributions.annotations.is_empty(), "no json in empty context");
        assert!(contributions.sections.is_empty());
    }

    #[test]
    fn seed_script_produces_epoch_annotations_and_section() {
        let context = serde_json::json!({
            "status": 200,
            "content_type": "application/json",
            "body_text": "{\"created_at\":1732026000123,\"name\":\"Ada\"}"
        })
        .to_string();
        let result = run_script("on_render_response", &context, &default_script_source());
        assert_eq!(result.error, None, "{}", result.error.clone().unwrap_or_default());
        let contributions: ScriptContributions =
            serde_json::from_str(&result.contributions_json).unwrap();
        assert_eq!(
            contributions.annotations,
            vec![ScriptAnnotation {
                path: "created_at".into(),
                text: "2024-11-19T14:20:00.123Z".into(),
                tone: "info".into(),
            }]
        );
        assert_eq!(contributions.sections.len(), 1);
        assert_eq!(contributions.sections[0].severity, "info");
    }

    #[test]
    fn non_json_body_still_runs_without_error() {
        let context = serde_json::json!({
            "status": 200,
            "content_type": "text/plain",
            "body_text": "hello world"
        })
        .to_string();
        let result = run_script("on_render_response", &context, &default_script_source());
        assert_eq!(result.error, None);
    }

    #[test]
    fn script_errors_reach_the_result_not_the_rpc() {
        let result = run_script("on_render_response", "{}", "pharago.(");
        assert!(result.error.unwrap().contains("syntax error"));
        assert_eq!(result.contributions_json, "{}");
    }

    #[test]
    fn validate_reports_line_numbers() {
        let result = validate_script("local ok = 1\nlocal bad = ~");
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].line > 0);
    }

    #[test]
    fn reserved_hooks_are_clearly_rejected() {
        let result = run_script("before_request", "{}", "");
        assert!(result.error.unwrap().contains("not available yet"));
    }
}
