use mlua::prelude::*;
use std::ffi::c_void;
use std::fmt::Write;

const MAX_JSON_DEPTH: usize = 200;
const MAX_INSPECT_DEPTH: usize = 5;

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

pub(super) fn register(lua: &Lua, api: &LuaTable) -> LuaResult<()> {
    let json = lua.create_table()?;
    json.set(
        "encode",
        lua.create_function(|_, value: LuaValue| {
            let mut out = String::new();
            encode_value(&value, &mut out, &mut Vec::new())?;
            Ok(out)
        })?,
    )?;
    json.set(
        "decode",
        lua.create_function(|lua, text: LuaString| {
            Ok(match decode(lua, &text.to_string_lossy()) {
                Ok(value) => (value, None),
                Err(message) => (LuaValue::Nil, Some(message)),
            })
        })?,
    )?;
    api.set("json", json)?;
    api.set(
        "inspect",
        lua.create_function(|_, value: LuaValue| {
            let mut out = String::new();
            inspect_value(&value, &mut out, &mut Vec::new());
            Ok(out)
        })?,
    )
}

fn push_json_string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn encode_value(
    value: &LuaValue,
    out: &mut String,
    stack: &mut Vec<*const c_void>,
) -> LuaResult<()> {
    match value {
        LuaValue::Boolean(b) => out.push_str(if *b { "true" } else { "false" }),
        LuaValue::Integer(i) => {
            let _ = write!(out, "{i}");
        }
        LuaValue::Number(n) => match serde_json::Number::from_f64(*n) {
            Some(number) => {
                let _ = write!(out, "{number}");
            }
            None => return Err(error("cannot encode NaN or infinity as json")),
        },
        LuaValue::String(s) => push_json_string(&s.to_string_lossy(), out),
        LuaValue::Table(table) => {
            let ptr = table.to_pointer();
            if stack.contains(&ptr) {
                return Err(error("cannot encode cyclic table as json"));
            }
            if stack.len() >= MAX_JSON_DEPTH {
                return Err(error("json too deeply nested"));
            }
            stack.push(ptr);
            let len = table.raw_len();
            if len > 0 {
                out.push('[');
                for i in 1..=len {
                    if i > 1 {
                        out.push(',');
                    }
                    encode_value(&table.raw_get::<LuaValue>(i)?, out, stack)?;
                }
                out.push(']');
            } else {
                let mut entries = Vec::new();
                for pair in table.pairs::<LuaValue, LuaValue>() {
                    if let (LuaValue::String(key), value) = pair? {
                        entries.push((key.to_string_lossy(), value));
                    }
                }
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                out.push('{');
                for (i, (key, value)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    push_json_string(key, out);
                    out.push(':');
                    encode_value(value, out, stack)?;
                }
                out.push('}');
            }
            stack.pop();
        }
        _ => out.push_str("null"),
    }
    Ok(())
}

fn exceeds_depth(text: &str) -> bool {
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    for byte in text.bytes() {
        if in_string {
            match (escaped, byte) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'[' | b'{' => {
                depth += 1;
                if depth > MAX_JSON_DEPTH {
                    return true;
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

fn decode(lua: &Lua, text: &str) -> Result<LuaValue, String> {
    if exceeds_depth(text) {
        return Err("json too deeply nested".to_owned());
    }
    let mut de = serde_json::Deserializer::from_str(text);
    de.disable_recursion_limit();
    let value = serde::Deserialize::deserialize(&mut de)
        .and_then(|v: serde_json::Value| de.end().map(|()| v))
        .map_err(|e| e.to_string())?;
    to_lua(lua, &value).map_err(|e| e.to_string())
}

fn to_lua(lua: &Lua, value: &serde_json::Value) -> LuaResult<LuaValue> {
    use serde_json::Value;
    Ok(match value {
        Value::Null => LuaValue::Nil,
        Value::Bool(b) => LuaValue::Boolean(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => LuaValue::Integer(i),
            None => LuaValue::Number(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::String(s) => LuaValue::String(lua.create_string(s)?),
        Value::Array(items) => {
            let table = lua.create_table_with_capacity(items.len(), 0)?;
            for (i, item) in items.iter().enumerate() {
                table.raw_set(i + 1, to_lua(lua, item)?)?;
            }
            LuaValue::Table(table)
        }
        Value::Object(map) => {
            let table = lua.create_table_with_capacity(0, map.len())?;
            for (key, item) in map {
                table.raw_set(key.as_str(), to_lua(lua, item)?)?;
            }
            LuaValue::Table(table)
        }
    })
}

fn key_rank(key: &LuaValue) -> u8 {
    match key {
        LuaValue::Integer(_) | LuaValue::Number(_) => 0,
        LuaValue::String(_) => 1,
        _ => 2,
    }
}

fn inspect_key(key: &LuaValue) -> String {
    match key {
        LuaValue::String(s) => s.to_string_lossy(),
        other => other.to_string().unwrap_or_default(),
    }
}

fn inspect_value(value: &LuaValue, out: &mut String, stack: &mut Vec<*const c_void>) {
    match value {
        LuaValue::String(s) => push_json_string(&s.to_string_lossy(), out),
        LuaValue::Table(table) => {
            let ptr = table.to_pointer();
            if stack.contains(&ptr) {
                out.push_str("<cycle>");
                return;
            }
            if stack.len() >= MAX_INSPECT_DEPTH {
                out.push_str("{...}");
                return;
            }
            stack.push(ptr);
            let len = table.raw_len();
            let mut entries: Vec<(LuaValue, LuaValue)> = table
                .pairs::<LuaValue, LuaValue>()
                .filter_map(Result::ok)
                .filter(
                    |(k, _)| {
                        !matches!(k, LuaValue::Integer(i) if *i >= 1 && usize::try_from(*i).is_ok_and(|i| i <= len))
                    },
                )
                .collect();
            entries.sort_by(|a, b| {
                key_rank(&a.0)
                    .cmp(&key_rank(&b.0))
                    .then_with(|| match (&a.0, &b.0) {
                        (LuaValue::Integer(x), LuaValue::Integer(y)) => x.cmp(y),
                        (x, y) => inspect_key(x).cmp(&inspect_key(y)),
                    })
            });
            out.push('{');
            let mut first = true;
            for i in 1..=len {
                if !first {
                    out.push_str(", ");
                }
                first = false;
                let item = table.raw_get::<LuaValue>(i).unwrap_or(LuaValue::Nil);
                inspect_value(&item, out, stack);
            }
            for (key, item) in &entries {
                if !first {
                    out.push_str(", ");
                }
                first = false;
                match key {
                    LuaValue::String(s) => out.push_str(&s.to_string_lossy()),
                    other => {
                        let _ = write!(out, "[{}]", inspect_key(other));
                    }
                }
                out.push_str(" = ");
                inspect_value(item, out, stack);
            }
            out.push('}');
            stack.pop();
        }
        other => out.push_str(&inspect_key(other)),
    }
}
