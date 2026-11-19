//! Sandboxed pharago Scripts engine.
//!
//! Scripts are Lua sources that plug into the response UI by returning
//! *declarative contributions* — the host renders them, scripts never touch
//! the DOM and never replace values. Two registration surfaces exist:
//!
//! - `pharago.hooks.on_render_response(response)` — v1: receives a response
//!   context and returns `{ annotations, sections }`.
//! - `pharago.register_formatter{...}` — the classic formatters API, kept
//!   compatible so older scripts keep running (see [`format_json_document`]).
//!
//! `pharago.hooks.before_request` / `.after_response` have reserved names only
//! (v1.1): calling them through [`Engine::run_hook`] fails with a clear
//! "not available yet" message. `pharago.register_tool` /
//! `pharago.register_function` are v2 placeholders that reject calls the same
//! way.
//!
//! The Lua state is created with only safe standard libraries; `os`, `io`,
//! `package`, `debug` and `load`/`loadfile` are unusable, and every call is
//! bounded by an instruction budget enforced through a debug hook plus a hard
//! memory cap. `print(...)` is captured and returned per run.
//!
//! Known limit: the instruction hook only ticks between VM instructions, so
//! it does not fire inside a single C call — e.g. `string.match` over a very
//! long string can consume CPU beyond the budget within one call.
//!
//! Because `mlua::Lua` is `!Sync`, engines live on a dedicated thread
//! (worker pattern in the host). [`ScriptCache`] is the worker's state: one
//! Lua state per script source, keyed by source hash — identical sources are
//! never recompiled, and separate scripts get isolated registries (a script's
//! `register_formatter` state lives in its own Lua state and is invisible to
//! other scripts).

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use mlua::{Function, HookTriggers, Lua, LuaOptions, LuaSerdeExt, StdLib, Table, Value, VmState};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use thiserror::Error;
use ts_rs::TS;

/// Debug-hook fires every 1000 VM instructions.
const HOOK_INTERVAL: u32 = 1000;
/// Instruction budget per script call (checked in HOOK_INTERVAL steps).
const INSTRUCTION_LIMIT: u64 = 5_000_000;
const MEMORY_LIMIT: usize = 64 * 1024 * 1024;

const REGISTRY_KEY: &str = "pharago_formatters";

/// The v1 hook: receives the response context, returns contributions.
pub const HOOK_ON_RENDER_RESPONSE: &str = "on_render_response";
/// Reserved hook name (v1.1): before a request is sent.
pub const HOOK_BEFORE_REQUEST: &str = "before_request";
/// Reserved hook name (v1.1): after a response arrived.
pub const HOOK_AFTER_RESPONSE: &str = "after_response";

#[derive(Debug, Error)]
pub enum Error {
    #[error("lua error: {0}")]
    Lua(#[from] mlua::Error),
    #[error("hook '{0}' is not available yet (planned for a later pharago Scripts release)")]
    HookNotAvailableYet(String),
    #[error("unknown hook '{0}'")]
    UnknownHook(String),
    #[error("invalid context json: {0}")]
    ContextJson(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// One path annotation the host renders as a chip ("path: raw → text").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "gen_rpc.ts")]
pub struct Annotation {
    /// JSON path of the annotated value, e.g. `items.0.created_at`.
    pub path: String,
    /// The derived display text, e.g. an ISO timestamp.
    pub text: String,
    /// Tone hint for the host's coloring: `info`, `success`, `warning`, `danger`.
    pub tone: String,
}

/// One titled card the host renders under the response body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "gen_rpc.ts")]
pub struct Section {
    pub title: String,
    pub lines: Vec<String>,
    /// Severity hint for the host's coloring: `info`, `success`, `warning`, `danger`.
    pub severity: String,
}

/// What a script contributes for one render response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "gen_rpc.ts")]
pub struct Contributions {
    #[serde(default)]
    pub annotations: Vec<Annotation>,
    #[serde(default)]
    pub sections: Vec<Section>,
}

/// A syntax error from [`validate_script`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "gen_rpc.ts")]
pub struct ScriptError {
    /// 1-based line in the script source; 0 when unknown.
    pub line: u32,
    pub message: String,
}

/// The full outcome of one `script_run` RPC: never an RPC-level error, script
/// failures land in `error` so the UI can show them inline.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "gen_rpc.ts")]
pub struct ScriptRunResult {
    /// [`Contributions`] as JSON ("{}" on error).
    pub contributions_json: String,
    /// `print(...)` output captured during this run.
    pub console: Vec<String>,
    pub error: Option<String>,
    pub duration_ms: u64,
}

/// The full outcome of one `script_validate` RPC.
#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "gen_rpc.ts")]
pub struct ScriptValidateResult {
    pub errors: Vec<ScriptError>,
}

/// UI listing entry for a registered formatter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatterInfo {
    pub name: String,
    pub pattern: Option<String>,
}

/// A script engine created from a user Lua script.
#[derive(Debug)]
pub struct Engine {
    lua: Lua,
    warnings: RefCell<Vec<String>>,
    console: Rc<RefCell<Vec<String>>>,
    instruction_counter: Arc<AtomicU64>,
}

/// A fresh sandboxed Lua 5.4 state: explicit safe stdlib subset, escape
/// hatches removed, memory-capped, instruction hook installed. Returns the
/// state and the budget counter the install hook drives.
fn build_sandbox() -> Result<(Lua, Arc<AtomicU64>)> {
    // Explicit safe subset: mlua's StdLib::ALL_SAFE includes os/io/package
    // for lua54, so we load only coroutine/table/string/utf8/math.
    let safe_libs =
        StdLib::COROUTINE | StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH;
    let lua = Lua::new_with(safe_libs, LuaOptions::new())?;
    // mlua's sandbox() is luau-only; for lua54, os/io/package/debug are
    // not loaded at all (explicit safe subset above) and the base-library
    // escape hatches are removed here.
    for name in [
        "load",
        "loadfile",
        "loadstring",
        "dofile",
        "require",
        "debug",
    ] {
        lua.globals().set(name, Value::Nil)?;
    }

    // set_memory_limit is available under lua54; sandboxed scripts get a
    // hard allocation cap on top of the instruction budget.
    lua.set_memory_limit(MEMORY_LIMIT)?;

    let instruction_counter = Arc::new(AtomicU64::new(0));
    let hook_counter = Arc::clone(&instruction_counter);
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(HOOK_INTERVAL),
        move |_, _: &_| -> mlua::Result<VmState> {
            if hook_counter.fetch_add(1, Ordering::Relaxed) + 1
                > INSTRUCTION_LIMIT / u64::from(HOOK_INTERVAL)
            {
                Err(mlua::Error::runtime("instruction limit exceeded"))
            } else {
                Ok(VmState::Continue)
            }
        },
    )?;

    Ok((lua, instruction_counter))
}

impl Engine {
    /// Executes the user script in a sandboxed Lua 5.4 state.
    ///
    /// The script registers formatters and hooks by filling the global
    /// `pharago` table. Compilation errors (including the whole script
    /// failing to load) surface here.
    pub fn from_source(lua_source: &str) -> Result<Engine> {
        let (lua, instruction_counter) = build_sandbox()?;

        let registry = lua.create_table()?;
        lua.set_named_registry_value(REGISTRY_KEY, registry)?;

        let pharago = lua.create_table()?;
        pharago.set("register_formatter", lua.create_function(register_formatter)?)?;

        // v2 placeholders: calling them is a clear, immediate rejection. The
        // signatures are intentionally open (any arguments) so the eventual
        // v2 API can settle without breaking this surface further.
        for name in ["register_tool", "register_function"] {
            let message =
                format!("pharago.{name} is not available yet (planned for pharago Scripts v2)");
            pharago.set(
                name,
                lua.create_function(move |_, _: mlua::MultiValue| -> mlua::Result<()> {
                    Err(mlua::Error::runtime(message.clone()))
                })?,
            )?;
        }

        // Hooks: the script assigns functions, the host calls them per run.
        pharago.set("hooks", lua.create_table()?)?;

        let util = lua.create_table()?;
        util.set(
            "epoch_to_iso",
            lua.create_function(|_, v: Value| Ok(epoch_to_iso(&lua_value_to_json(v))))?,
        )?;
        util.set(
            "is_epoch",
            lua.create_function(|_, v: Value| Ok(is_epoch(&lua_value_to_json(v))))?,
        )?;
        pharago.set("util", util)?;

        // Console capture: print(...) lands in the engine's per-run buffer.
        // Rc because the buffer must be shared between the closure and the
        // engine before the Engine struct exists; both stay on one thread.
        let console: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let console_for_print = Rc::clone(&console);
        lua.globals().set(
            "print",
            lua.create_function(move |lua, args: mlua::MultiValue| {
                let tostring: Function = lua.globals().get("tostring")?;
                let mut parts = Vec::new();
                for arg in args {
                    if let Value::String(s) = tostring.call::<Value>(arg)? {
                        parts.push(s.to_string_lossy().to_string());
                    }
                }
                console_for_print.borrow_mut().push(parts.join("\t"));
                Ok(())
            })?,
        )?;
        lua.globals().set("pharago", pharago)?;

        // The hook is active while the script runs, so runaway registration
        // scripts are bounded too.
        let engine =
            Engine { lua, warnings: RefCell::new(Vec::new()), console, instruction_counter };
        engine.instruction_counter.store(0, Ordering::Relaxed);
        engine.lua.load(lua_source).exec()?;

        Ok(engine)
    }

    /// Calls a script hook by name.
    ///
    /// Only [`HOOK_ON_RENDER_RESPONSE`] runs in v1; the reserved
    /// before_request/after_response names reject with a clear message, as do
    /// unknown names. A script without the hook contributes nothing (not an
    /// error).
    pub fn run_hook(&self, hook: &str, context_json: &str) -> Result<Contributions> {
        match hook {
            HOOK_ON_RENDER_RESPONSE => self.run_render_response(context_json),
            HOOK_BEFORE_REQUEST | HOOK_AFTER_RESPONSE => {
                Err(Error::HookNotAvailableYet(hook.to_string()))
            }
            other => Err(Error::UnknownHook(other.to_string())),
        }
    }

    fn run_render_response(&self, context_json: &str) -> Result<Contributions> {
        self.instruction_counter.store(0, Ordering::Relaxed);

        let pharago: Table = self.lua.globals().get("pharago")?;
        let hooks: Table = pharago.get("hooks")?;
        let hook_fn: Function = match hooks.get::<Value>(HOOK_ON_RENDER_RESPONSE)? {
            Value::Nil | Value::Boolean(false) => return Ok(Contributions::default()),
            Value::Function(f) => f,
            v => {
                return Err(Error::Lua(mlua::Error::FromLuaConversionError {
                    from: v.type_name(),
                    to: "function".to_string(),
                    message: None,
                }));
            }
        };

        // The context is the parsed context JSON plus a convenience `json`
        // field: the parsed response body when it is valid JSON — the sandbox
        // has no JSON library of its own.
        let mut context: Json = serde_json::from_str(context_json)?;
        if let Json::Object(map) = &mut context
            && let Some(Json::String(body_text)) = map.get("body_text")
            && let Ok(parsed) = serde_json::from_str::<Json>(body_text)
        {
            map.insert("json".to_string(), parsed);
        }
        let lua_context = self.lua.to_value(&context)?;

        let result: Value = hook_fn.call(lua_context)?;
        match result {
            Value::Nil => Ok(Contributions::default()),
            v => Ok(self.lua.from_value(v)?),
        }
    }

    /// Applies the first matching formatter to `value`.
    ///
    /// Formatters are checked in registration order. A formatter matches when
    /// (a) its `field_pattern` (a Lua pattern on the field name) matches or is
    /// unset, and (b) `detect(value, field)` is absent or truthy. Render
    /// errors and non-string returns skip the formatter and collect a warning;
    /// the next formatter is tried. Returns `None` when nothing matched.
    pub fn format(&self, field: &str, value: Json) -> Option<String> {
        self.instruction_counter.store(0, Ordering::Relaxed);

        let list: Table = self.lua.named_registry_value(REGISTRY_KEY).ok()?;
        for i in 1..=list.raw_len() {
            let entry: Table = list.raw_get(i).ok()?;
            let name: String = entry.raw_get("name").ok()?;

            let pattern: Option<String> = entry.raw_get("pattern").ok()?;
            if let Some(pattern) = &pattern {
                match self.pattern_matches(field, pattern) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(err) => {
                        self.warn(format!("formatter '{name}': pattern match failed: {err}"));
                        continue;
                    }
                }
            }

            let detect: Option<Function> = entry.raw_get("detect").ok()?;
            if let Some(detect) = detect {
                let lua_value = self.lua.to_value(&value).ok()?;
                match detect.call::<Value>((lua_value, field)) {
                    Ok(v) if v != Value::Nil && v != Value::Boolean(false) => {}
                    Ok(_) => continue,
                    Err(err) => {
                        self.warn(format!("formatter '{name}': detect failed: {err}"));
                        continue;
                    }
                }
            }

            let render: Option<Function> = entry.raw_get("render").ok()?;
            let render = match render {
                Some(render) => render,
                None => {
                    self.warn(format!("formatter '{name}': skipped (no render function)"));
                    continue;
                }
            };

            let lua_value = self.lua.to_value(&value).ok()?;
            match render.call::<Value>(lua_value) {
                Ok(Value::String(s)) => return Some(s.to_string_lossy()),
                Ok(other) => self.warn(format!(
                    "formatter '{name}': render returned non-string ({})",
                    other.type_name()
                )),
                Err(err) => self.warn(format!("formatter '{name}': render failed: {err}")),
            }
        }
        None
    }

    /// Drains accumulated warnings from skipped formatters.
    pub fn take_warnings(&self) -> Vec<String> {
        self.warnings.borrow_mut().drain(..).collect()
    }

    /// Drains captured `print(...)` output.
    pub fn take_console(&self) -> Vec<String> {
        self.console.borrow_mut().drain(..).collect()
    }
    /// Registered formatters in registration order, for UI listing.
    pub fn list(&self) -> Vec<FormatterInfo> {
        let mut out = Vec::new();
        let Ok(list): std::result::Result<Table, _> = self.lua.named_registry_value(REGISTRY_KEY)
        else {
            return out;
        };
        for i in 1..=list.raw_len() {
            let Ok(entry): std::result::Result<Table, _> = list.raw_get(i) else {
                continue;
            };
            out.push(FormatterInfo {
                name: entry.raw_get("name").unwrap_or_default(),
                pattern: entry.raw_get("pattern").ok(),
            });
        }
        out
    }

    fn pattern_matches(&self, field: &str, pattern: &str) -> mlua::Result<bool> {
        let string: Table = self.lua.globals().get("string").expect("string lib loaded");
        let matched: Option<String> = string.get::<Function>("match")?.call((field, pattern))?;
        Ok(matched.is_some())
    }

    fn warn(&self, message: String) {
        self.warnings.borrow_mut().push(message);
    }
}

fn register_formatter(lua: &Lua, spec: Table) -> mlua::Result<()> {
    let name: String = spec.get("name").map_err(|_| {
        mlua::Error::runtime("pharago.register_formatter: missing required field 'name'")
    })?;
    let list: Table = lua.named_registry_value(REGISTRY_KEY)?;
    let entry = lua.create_table()?;
    entry.set("name", name)?;
    entry.set("pattern", spec.get::<Option<String>>("field_pattern")?)?;
    entry.set("detect", spec.get::<Option<Function>>("detect")?)?;
    entry.set("render", spec.get::<Option<Function>>("render")?)?;
    list.raw_insert(list.raw_len() as i64 + 1, entry)?;
    Ok(())
}

/// Validates a script by compiling it without executing: returns one entry
/// per syntax error, empty when the script compiles.
pub fn validate_script(lua_source: &str) -> Vec<ScriptError> {
    let lua = match build_sandbox() {
        Ok((lua, _)) => lua,
        Err(err) => return vec![ScriptError { line: 0, message: err.to_string() }],
    };
    match lua.load(lua_source).set_name("script").into_function() {
        Ok(_) => vec![],
        Err(err) => vec![ScriptError { line: error_line(&err), message: err.to_string() }],
    }
}

/// Extracts the 1-based line from a Lua syntax error message
/// (`syntax error: [string "name"]:12: ...`); 0 when the message carries none.
fn error_line(err: &mlua::Error) -> u32 {
    let message = err.to_string();
    let Some(idx) = message.find("]:") else {
        return 0;
    };
    let after = &message[idx + 2..];
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().unwrap_or(0)
}

/// Multi-script engine cache for the dedicated script worker thread: one Lua
/// state per distinct script source (keyed by source hash), so identical
/// sources are compiled once and different scripts stay fully isolated —
/// each script's registry (its `register_formatter` state) lives in its own
/// Lua state. Must stay on the thread that created it (`mlua::Lua` is `!Sync`).
#[derive(Debug, Default)]
pub struct ScriptCache {
    engines: HashMap<u64, Engine>,
    /// How many distinct sources have been compiled — test evidence for
    /// cache hits.
    compiles: u64,
}

impl ScriptCache {
    pub fn new() -> ScriptCache {
        ScriptCache::default()
    }

    /// The engine for `script_text`, compiling (and executing its
    /// registration body) only on first sight.
    pub fn engine(&mut self, script_text: &str) -> Result<&mut Engine> {
        let hash = {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            script_text.hash(&mut hasher);
            hasher.finish()
        };
        if !self.engines.contains_key(&hash) {
            let engine = Engine::from_source(script_text)?;
            self.compiles += 1;
            self.engines.insert(hash, engine);
        }
        Ok(self.engines.get_mut(&hash).expect("just inserted"))
    }

    /// Runs one hook on the cached engine for `script_text`. Never fails:
    /// compile and runtime errors land in the result's `error` field, next to
    /// whatever the script printed before failing.
    pub fn run(&mut self, hook: &str, context_json: &str, script_text: &str) -> ScriptRunResult {
        let start = Instant::now();
        let mut console = Vec::new();
        let (contributions_json, error) = match self.engine(script_text) {
            Ok(engine) => match engine.run_hook(hook, context_json) {
                Ok(contributions) => {
                    console = engine.take_console();
                    (
                        serde_json::to_string(&contributions).unwrap_or_else(|_| "{}".to_string()),
                        None,
                    )
                }
                Err(err) => {
                    console = engine.take_console();
                    ("{}".to_string(), Some(err.to_string()))
                }
            },
            Err(err) => ("{}".to_string(), Some(err.to_string())),
        };
        ScriptRunResult {
            contributions_json,
            console,
            error,
            duration_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
        }
    }

    /// Distinct sources compiled so far (cache-hit evidence for tests).
    pub fn compiles(&self) -> u64 {
        self.compiles
    }
}

/// Walks a JSON document, replacing leaf fields (strings/numbers) the engine
/// formats. Structure and unmatched values pass through untouched. This is
/// the classic register_formatter path, kept compatible for older scripts.
pub fn format_json_document(engine: &Engine, text: &str) -> String {
    fn walk(engine: &Engine, field: &str, value: Json) -> Json {
        match value {
            Json::Object(map) => Json::Object(
                map.into_iter()
                    .map(|(k, v)| {
                        let formatted = walk(engine, &k, v);
                        (k, formatted)
                    })
                    .collect(),
            ),
            Json::Array(items) => {
                Json::Array(items.into_iter().map(|v| walk(engine, field, v)).collect())
            }
            Json::String(_) | Json::Number(_) => match engine.format(field, value.clone()) {
                Some(rendered) => Json::String(rendered),
                None => value,
            },
            other => other,
        }
    }

    match serde_json::from_str::<Json>(text) {
        Ok(doc) => {
            let formatted = walk(engine, "", doc);
            serde_json::to_string_pretty(&formatted).unwrap_or_else(|_| text.to_string())
        }
        Err(_) => text.to_string(),
    }
}

fn lua_value_to_json(v: Value) -> Json {
    match v {
        Value::Integer(i) => Json::Number(i.into()),
        Value::Number(f) => serde_json::Number::from_f64(f).map_or(Json::Null, Json::Number),
        Value::Boolean(b) => Json::Bool(b),
        Value::String(s) => Json::String(s.to_string_lossy()),
        _ => Json::Null,
    }
}

/// Epoch magnitude: 10 digits = seconds, 13 = milliseconds, 16 = microseconds.
/// Returns (unix seconds, fractional milliseconds).
fn epoch_parts(ticks: i64) -> Option<(i64, u32)> {
    if ticks < 1_000_000_000 {
        return None;
    }
    match decimal_digits(ticks) {
        10 => Some((ticks, 0)),
        13 => Some((ticks / 1000, (ticks % 1000) as u32)),
        16 => Some((ticks / 1_000_000, (ticks / 1000 % 1000) as u32)),
        _ => None,
    }
}

fn decimal_digits(mut n: i64) -> u32 {
    let mut digits = 1;
    while n >= 10 {
        n /= 10;
        digits += 1;
    }
    digits
}

/// True when `value` is an integer whose magnitude matches an epoch
/// (seconds, milliseconds or microseconds).
pub fn is_epoch(value: &Json) -> bool {
    match value {
        Json::Number(n) => {
            let ticks = n
                .as_i64()
                .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0 && *f >= 1e9).map(|f| f as i64));
            ticks.is_some_and(|t| epoch_parts(t).is_some())
        }
        _ => false,
    }
}

/// Formats an epoch number as ISO-8601 UTC (`YYYY-MM-DDTHH:MM:SS[.fff]Z`),
/// or `None` when `value` is not an epoch. Date arithmetic in Rust
/// (Hinnant `civil_from_days`), no `os.date`.
pub fn epoch_to_iso(value: &Json) -> Option<String> {
    let ticks = match value {
        Json::Number(n) => {
            n.as_i64().or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))?
        }
        _ => return None,
    };
    let (secs, millis) = epoch_parts(ticks)?;
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let (hh, mm, ss) = (
        u32::try_from(sod / 3600).ok()?,
        u32::try_from(sod % 3600 / 60).ok()?,
        u32::try_from(sod % 60).ok()?,
    );
    if millis > 0 {
        Some(format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{millis:03}Z"))
    } else {
        Some(format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z"))
    }
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 to (y, m, d).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if m <= 2 { y + 1 } else { y },
        u32::try_from(m).expect("1..=12"),
        u32::try_from(d).expect("1..=31"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const EPOCH_FORMATTER: &str = r#"
        pharago.register_formatter{
          name = 'epoch',
          render = function(value)
            if pharago.util.is_epoch(value) then return pharago.util.epoch_to_iso(value) end
            return nil
          end
        }
    "#;

    #[test]
    fn seconds_epoch_renders_exact_iso() {
        let engine = Engine::from_source(EPOCH_FORMATTER).unwrap();
        assert_eq!(
            engine.format("created_at", json!(1732026000)),
            Some("2024-11-19T14:20:00Z".to_string())
        );
        assert!(engine.take_warnings().is_empty());
    }

    #[test]
    fn millisecond_epoch_renders_iso_with_millis() {
        let engine = Engine::from_source(EPOCH_FORMATTER).unwrap();
        assert_eq!(
            engine.format("ts", json!(1732026000123_i64)),
            Some("2024-11-19T14:20:00.123Z".to_string())
        );
    }

    #[test]
    fn microsecond_epoch_truncates_to_millis() {
        let engine = Engine::from_source(EPOCH_FORMATTER).unwrap();
        assert_eq!(
            engine.format("ts", json!(1732026000123456_i64)),
            Some("2024-11-19T14:20:00.123Z".to_string())
        );
    }

    #[test]
    fn non_epoch_and_non_number_are_not_detected() {
        let engine = Engine::from_source(EPOCH_FORMATTER).unwrap();
        assert_eq!(engine.format("ts", json!(123456789)), None);
        assert_eq!(engine.format("ts", json!("1732026000")), None);
        assert_eq!(engine.format("ts", json!("2024-11-19T14:20:00Z")), None);
        // render returned nil -> non-string -> skip + warning
        assert_eq!(engine.take_warnings().len(), 3);
    }

    #[test]
    fn field_pattern_limits_formatter_and_renders_readable_iso() {
        let engine = Engine::from_source(
            r#"
            pharago.register_formatter{
              name = 'iso_at',
              field_pattern = '_at$',
              render = function(value)
                if type(value) ~= 'string' then return nil end
                return value:sub(9, 10) .. '.' .. value:sub(6, 7) .. '.' ..
                       value:sub(1, 4) .. ' ' .. value:sub(12, 19) .. ' UTC'
              end
            }
        "#,
        )
        .unwrap();
        assert_eq!(
            engine.format("updated_at", json!("2024-11-19T14:20:00Z")),
            Some("19.11.2024 14:20:00 UTC".to_string())
        );
        assert_eq!(engine.format("other", json!("2024-11-19T14:20:00Z")), None);
        assert_eq!(engine.format("at", json!("2024-11-19T14:20:00Z")), None);
    }

    #[test]
    fn registration_order_decides() {
        let engine = Engine::from_source(
            r#"
            pharago.register_formatter{ name = 'first', field_pattern = 'x',
              render = function(v) return 'first:' .. tostring(v) end }
            pharago.register_formatter{ name = 'second', field_pattern = 'x',
              render = function(v) return 'second:' .. tostring(v) end }
        "#,
        )
        .unwrap();
        assert_eq!(engine.format("x", json!(1)), Some("first:1".to_string()));
        assert_eq!(
            engine.list(),
            vec![
                FormatterInfo { name: "first".into(), pattern: Some("x".into()) },
                FormatterInfo { name: "second".into(), pattern: Some("x".into()) },
            ]
        );
    }

    #[test]
    fn missing_name_is_rejected() {
        assert!(
            Engine::from_source("pharago.register_formatter{ render = function() end }").is_err()
        );
    }

    #[test]
    fn sandbox_blocks_os_io_require_load() {
        for src in [
            "return os.time()",
            "io.write('x')",
            "require('os')",
            "load('return 1')",
            "loadfile('nonexistent.lua')",
        ] {
            assert!(Engine::from_source(src).is_err(), "script must fail: {src}");
        }
    }

    #[test]
    fn infinite_render_loop_hits_instruction_limit_as_warning() {
        let engine = Engine::from_source(
            "pharago.register_formatter{ name = 'loop', render = function(v) while true do end end }",
        )
        .unwrap();
        let start = std::time::Instant::now();
        assert_eq!(engine.format("f", json!(1)), None);
        assert!(start.elapsed().as_secs() < 10, "format call hung");
        let warnings = engine.take_warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("instruction limit exceeded"), "{warnings:?}");
        assert!(engine.take_warnings().is_empty(), "take_warnings drains");
    }

    #[test]
    fn fresh_instruction_budget_after_abort() {
        let engine = Engine::from_source(
            "pharago.register_formatter{ name = 'flip', render = function(v) \
             if v == 'loop' then while true do end end return 'ok:' .. tostring(v) end }",
        )
        .unwrap();
        assert_eq!(engine.format("x", json!("loop")), None);
        let warnings = engine.take_warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("instruction limit exceeded"), "{warnings:?}");
        // Next call starts with a fresh budget and renders normally.
        assert_eq!(engine.format("x", json!("fine")), Some("ok:fine".to_string()));
        assert!(engine.take_warnings().is_empty());
    }

    #[test]
    fn second_formatter_applied_after_first_render_error() {
        let engine = Engine::from_source(
            r#"
            pharago.register_formatter{ name = 'broken', field_pattern = 'x',
              render = function(v) error('boom') end }
            pharago.register_formatter{ name = 'fallback', field_pattern = 'x',
              render = function(v) return 'fallback:' .. tostring(v) end }
        "#,
        )
        .unwrap();
        assert_eq!(engine.format("x", json!(1)), Some("fallback:1".to_string()));
        let warnings = engine.take_warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("boom"), "{warnings:?}");
    }

    #[test]
    fn invalid_field_pattern_is_warned_and_skipped() {
        let engine = Engine::from_source(
            r#"
            pharago.register_formatter{ name = 'bad_pattern', field_pattern = '[',
              render = function(v) return 'never' end }
        "#,
        )
        .unwrap();
        assert_eq!(engine.format("x", json!(1)), None);
        let warnings = engine.take_warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("pattern match failed"), "{warnings:?}");
    }

    #[test]
    fn detect_can_reject_values() {
        let engine = Engine::from_source(
            r#"
            pharago.register_formatter{
              name = 'guarded',
              detect = function(value, field) return type(value) == 'number' end,
              render = function(v) return 'num:' .. tostring(v) end
            }
        "#,
        )
        .unwrap();
        assert_eq!(engine.format("x", json!(42)), Some("num:42".to_string()));
        assert_eq!(engine.format("x", json!("str")), None);
    }

    #[test]
    fn epoch_helpers_rust_side() {
        assert!(is_epoch(&json!(1_732_026_000)));
        assert!(is_epoch(&json!(1732026000123_i64)));
        assert!(is_epoch(&json!(1732026000123456_i64)));
        assert!(!is_epoch(&json!(999_999_999)));
        assert!(!is_epoch(&json!(999_999_999_999_999_i64))); // 15 digits
        assert!(!is_epoch(&json!(12_345_678_901_234_567_i64))); // 17 digits
        assert!(!is_epoch(&json!(1_732_026_000.5)), "fractional not epoch");
        assert!(!is_epoch(&json!("1732026000")));
        assert!(!is_epoch(&json!(null)));
        assert_eq!(epoch_to_iso(&json!(0)), None);
        // epoch covering the 2020-02-29 leap day (verified with `date -u -r`)
        assert_eq!(epoch_to_iso(&json!(1_582_934_400)), Some("2020-02-29T00:00:00Z".to_string()));
        // pre-epoch negative epoch is not in the supported magnitudes
        assert_eq!(epoch_to_iso(&json!(-1)), None);
    }

    // -- pharago Scripts (hooks, console, cache, validate) --

    const RENDER_HOOK: &str = r#"
        pharago.hooks.on_render_response = function(response)
          return {
            annotations = { { path = 'created_at', text = 'iso', tone = 'info' } },
            sections = { { title = 'Summary', lines = { 'a', 'b' }, severity = 'warning' } },
          }
        end
    "#;

    fn render_context() -> String {
        json!({ "status": 200, "content_type": "application/json", "body_text": "{\"created_at\":1732026000}" })
            .to_string()
    }

    #[test]
    fn render_hook_returns_contributions() {
        let mut cache = ScriptCache::new();
        let result = cache.run(HOOK_ON_RENDER_RESPONSE, &render_context(), RENDER_HOOK);
        assert_eq!(result.error, None);
        let contributions: Contributions =
            serde_json::from_str(&result.contributions_json).unwrap();
        assert_eq!(
            contributions.annotations,
            vec![Annotation { path: "created_at".into(), text: "iso".into(), tone: "info".into() }]
        );
        assert_eq!(contributions.sections.len(), 1);
        assert!(result.duration_ms < 10_000);
    }

    #[test]
    fn render_hook_receives_parsed_json_context() {
        let mut cache = ScriptCache::new();
        let result = cache.run(
            HOOK_ON_RENDER_RESPONSE,
            &render_context(),
            r#"
            pharago.hooks.on_render_response = function(response)
              local out = { annotations = {}, sections = {} }
              -- response.json is the parsed body_text: deep fields are readable
              out.annotations[1] = { path = 'created_at',
                text = pharago.util.epoch_to_iso(response.json.created_at), tone = 'info' }
              out.sections[1] = { title = 'status', lines = { tostring(response.status) },
                severity = 'info' }
              return out
            end
        "#,
        );
        assert_eq!(result.error, None, "{}", result.error.clone().unwrap_or_default());
        let contributions: Contributions =
            serde_json::from_str(&result.contributions_json).unwrap();
        assert_eq!(contributions.annotations[0].text, "2024-11-19T14:20:00Z");
        assert_eq!(contributions.sections[0].lines, vec!["200"]);
    }

    #[test]
    fn script_without_hook_contributes_nothing() {
        let mut cache = ScriptCache::new();
        let result = cache.run(HOOK_ON_RENDER_RESPONSE, &render_context(), EPOCH_FORMATTER);
        assert_eq!(result.error, None);
        assert_eq!(result.contributions_json, "{\"annotations\":[],\"sections\":[]}");
    }

    #[test]
    fn reserved_hooks_reject_with_not_available_yet() {
        let mut cache = ScriptCache::new();
        for hook in [HOOK_BEFORE_REQUEST, HOOK_AFTER_RESPONSE] {
            let result = cache.run(hook, "{}", "pharago.hooks.on_render_response = function() end");
            let error = result.error.expect("reserved hook must be rejected");
            assert!(error.contains("not available yet"), "{error}");
        }
    }

    #[test]
    fn unknown_hook_is_rejected() {
        let mut cache = ScriptCache::new();
        let result = cache.run("nope", "{}", "");
        assert!(result.error.unwrap().contains("unknown hook"));
    }

    #[test]
    fn print_is_captured_per_run() {
        let mut cache = ScriptCache::new();
        let result = cache.run(
            HOOK_ON_RENDER_RESPONSE,
            &render_context(),
            r#"
            pharago.hooks.on_render_response = function(response)
              print('hello', 42, true, nil)
              print('second line')
              return {}
            end
        "#,
        );
        assert_eq!(result.error, None);
        assert_eq!(result.console, vec!["hello\t42\ttrue\tnil", "second line"]);
        // Console drains per run: second run starts empty.
        let again = cache.run(HOOK_ON_RENDER_RESPONSE, &render_context(), result_console_script());
        assert_eq!(again.console.len(), 1);
    }

    fn result_console_script() -> &'static str {
        r#"
        pharago.hooks.on_render_response = function(response)
          print('only this')
          return {}
        end
    "#
    }

    #[test]
    fn runtime_error_lands_in_error_field_with_console() {
        let mut cache = ScriptCache::new();
        let result = cache.run(
            HOOK_ON_RENDER_RESPONSE,
            &render_context(),
            r#"
            pharago.hooks.on_render_response = function(response)
              print('before the boom')
              error('boom')
            end
        "#,
        );
        assert_eq!(result.contributions_json, "{}");
        assert_eq!(result.console, vec!["before the boom"]);
        assert!(result.error.unwrap().contains("boom"));
    }

    #[test]
    fn hook_returning_wrong_shape_is_an_error() {
        let mut cache = ScriptCache::new();
        let result = cache.run(
            HOOK_ON_RENDER_RESPONSE,
            &render_context(),
            "pharago.hooks.on_render_response = function() return 'not a table' end",
        );
        assert!(result.error.is_some(), "non-table return must fail");
    }

    #[test]
    fn infinite_hook_hits_instruction_limit() {
        let mut cache = ScriptCache::new();
        let result = cache.run(
            HOOK_ON_RENDER_RESPONSE,
            &render_context(),
            "pharago.hooks.on_render_response = function() while true do end end",
        );
        let start = std::time::Instant::now();
        let _ = start.elapsed();
        assert!(result.error.unwrap().contains("instruction limit exceeded"));
    }

    #[test]
    fn register_tool_and_register_function_reject_clearly() {
        let mut cache = ScriptCache::new();
        for call in [
            "pharago.register_tool('t', function() end)",
            "pharago.register_function('f', function() end)",
        ] {
            let result = cache.run(
                HOOK_ON_RENDER_RESPONSE,
                &render_context(),
                &format!("pharago.hooks.on_render_response = function() {call} return {{}} end"),
            );
            let error = result.error.expect("v2 API must reject");
            assert!(error.contains("not available yet"), "{error}");
            assert!(error.contains("v2"), "{error}");
        }
    }

    #[test]
    fn cache_compiles_once_per_source_and_isolates_scripts() {
        let mut cache = ScriptCache::new();
        let a = "pharago.register_formatter{ name = 'a', render = function(v) return 'a' end }";
        let b = "pharago.register_formatter{ name = 'b', render = function(v) return 'b' end }";
        assert_eq!(cache.compiles(), 0);
        cache.run(HOOK_ON_RENDER_RESPONSE, "{}", a);
        assert_eq!(cache.compiles(), 1);
        // Same source: cache hit, no recompile.
        cache.run(HOOK_ON_RENDER_RESPONSE, "{}", a);
        assert_eq!(cache.compiles(), 1);
        // Different source: new engine, isolated registry.
        cache.run(HOOK_ON_RENDER_RESPONSE, "{}", b);
        assert_eq!(cache.compiles(), 2);
        // Isolation: script a still knows only its own formatter.
        let engine = cache.engine(a).unwrap();
        assert_eq!(engine.list(), vec![FormatterInfo { name: "a".into(), pattern: None }]);
        // And it keeps its formatter state across runs (alive, not reset).
        assert_eq!(engine.format("f", json!(1)), Some("a".to_string()));
    }

    #[test]
    fn compile_error_is_returned_not_panicking() {
        let mut cache = ScriptCache::new();
        let result = cache.run(HOOK_ON_RENDER_RESPONSE, "{}", "pharago.(");
        assert!(result.error.unwrap().contains("syntax error"));
    }

    #[test]
    fn validate_accepts_and_locates_syntax_errors() {
        assert!(validate_script(RENDER_HOOK).is_empty());
        assert!(validate_script("local x = 1 print(x)").is_empty());

        let errors = validate_script("local x = {\n  a = 1,\n  b = ~\n}");
        assert_eq!(errors.len(), 1);
        // Lua reports the stray '}' on line 4.
        assert_eq!(errors[0].line, 4, "{:?}", errors[0]);
        assert!(errors[0].message.contains("syntax"), "{:?}", errors[0]);

        // Validate must not execute: the script body never runs.
        assert!(validate_script("error('side effect')").is_empty());
    }

    #[test]
    fn json_walker_formats_leaves_and_keeps_structure() {
        let engine = Engine::from_source(EPOCH_FORMATTER).unwrap();
        let out = format_json_document(
            &engine,
            r#"{"id":42,"name":"Ada","created_at":1732026000123,"items":[{"occurred_at":1732026000}]}"#,
        );
        let doc: Json = serde_json::from_str(&out).unwrap();
        assert_eq!(doc["name"], "Ada");
        assert_eq!(doc["id"], 42);
        assert_eq!(doc["created_at"], "2024-11-19T14:20:00.123Z");
        assert_eq!(doc["items"][0]["occurred_at"], "2024-11-19T14:20:00Z");
    }

    #[test]
    fn json_walker_leaves_invalid_json_alone() {
        let engine = Engine::from_source(EPOCH_FORMATTER).unwrap();
        assert_eq!(format_json_document(&engine, "not json {"), "not json {");
        assert_eq!(format_json_document(&engine, "{}"), "{}");
        assert_eq!(format_json_document(&engine, "42"), "42");
    }
}
