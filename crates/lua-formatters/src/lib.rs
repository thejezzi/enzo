//! Sandboxed Lua formatter engine for pharago.
//!
//! Users register UI formatters from a Lua script via the global `pharago`
//! table. The Lua state is created with only safe standard libraries; `os`,
//! `io`, `package`, `debug` and `load`/`loadfile` are unusable, and every
//! [`Engine::format`] call is bounded by an instruction budget enforced
//! through a debug hook.
//!
//! Known limit: the instruction hook only ticks between VM instructions, so
//! it does not fire inside a single C call — e.g. `string.match` over a very
//! long string can consume CPU beyond the budget within one call.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use mlua::{Function, HookTriggers, Lua, LuaOptions, LuaSerdeExt, StdLib, Table, Value, VmState};
use serde_json::Value as Json;
use thiserror::Error;

/// Debug-hook fires every 1000 VM instructions.
const HOOK_INTERVAL: u32 = 1000;
/// Instruction budget per format call (checked in HOOK_INTERVAL steps).
const INSTRUCTION_LIMIT: u64 = 5_000_000;
const MEMORY_LIMIT: usize = 64 * 1024 * 1024;

const REGISTRY_KEY: &str = "pharago_formatters";

#[derive(Debug, Error)]
pub enum Error {
    #[error("lua error: {0}")]
    Lua(#[from] mlua::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// UI listing entry for a registered formatter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatterInfo {
    pub name: String,
    pub pattern: Option<String>,
}

/// A formatter engine created from a user Lua script.
#[derive(Debug)]
pub struct Engine {
    lua: Lua,
    warnings: RefCell<Vec<String>>,
    instruction_counter: Arc<AtomicU64>,
}

impl Engine {
    /// Executes the user script in a sandboxed Lua 5.4 state.
    ///
    /// The script registers formatters by calling
    /// `pharago.register_formatter{ name = '...', field_pattern = '...',
    /// detect = function(value, field) ... end, render = function(value) ... end }`.
    /// Only `name` is required.
    pub fn from_source(lua_source: &str) -> Result<Engine> {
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

        let registry = lua.create_table()?;
        lua.set_named_registry_value(REGISTRY_KEY, registry)?;

        let pharago = lua.create_table()?;
        pharago.set(
            "register_formatter",
            lua.create_function(register_formatter)?,
        )?;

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
        lua.globals().set("pharago", pharago)?;

        // The hook is active while the script runs, so runaway registration
        // scripts are bounded too.
        instruction_counter.store(0, Ordering::Relaxed);
        lua.load(lua_source).exec()?;

        Ok(Engine {
            lua,
            warnings: RefCell::new(Vec::new()),
            instruction_counter,
        })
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
            let ticks = n.as_i64().or_else(|| {
                n.as_f64()
                    .filter(|f| f.fract() == 0.0 && *f >= 1e9)
                    .map(|f| f as i64)
            });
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
        Json::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))?,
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
        Some(format!(
            "{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{millis:03}Z"
        ))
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
                FormatterInfo {
                    name: "first".into(),
                    pattern: Some("x".into())
                },
                FormatterInfo {
                    name: "second".into(),
                    pattern: Some("x".into())
                },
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
        assert!(
            warnings[0].contains("instruction limit exceeded"),
            "{warnings:?}"
        );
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
        assert!(
            warnings[0].contains("instruction limit exceeded"),
            "{warnings:?}"
        );
        // Next call starts with a fresh budget and renders normally.
        assert_eq!(
            engine.format("x", json!("fine")),
            Some("ok:fine".to_string())
        );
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
        assert_eq!(
            epoch_to_iso(&json!(1_582_934_400)),
            Some("2020-02-29T00:00:00Z".to_string())
        );
        // pre-epoch negative epoch is not in the supported magnitudes
        assert_eq!(epoch_to_iso(&json!(-1)), None);
    }
}
