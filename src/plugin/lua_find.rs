use super::{char_pos, pos_table, queue_edits, read_open, span, text_of};
use crate::plugin::lua_value::lua_int;
use mlua::prelude::*;
use monster_regex::engine::{backtracking::BacktrackingRegex, CompiledRegex};
use monster_regex::{Captures, Flags};
use std::ops::Range;

const DEFAULT_LIMIT: usize = 10_000;

struct FindOptions {
    regex: bool,
    whole_word: bool,
    ignore_case: bool,
    range: Option<LuaTable>,
    limit: usize,
}

struct Found {
    start: (i64, i64),
    stop: (i64, i64),
    captures: Captures,
}

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

fn parse_options(lua: &Lua, what: &str, opts: Option<&LuaTable>) -> LuaResult<FindOptions> {
    let mut options = FindOptions {
        regex: false,
        whole_word: false,
        ignore_case: false,
        range: None,
        limit: DEFAULT_LIMIT,
    };
    let Some(opts) = opts else {
        return Ok(options);
    };
    for pair in opts.pairs::<String, LuaValue>() {
        let (key, value) = pair?;
        match key.as_str() {
            "regex" => options.regex = bool::from_lua(value, lua)?,
            "whole_word" => options.whole_word = bool::from_lua(value, lua)?,
            "ignore_case" => options.ignore_case = bool::from_lua(value, lua)?,
            "range" => options.range = Some(LuaTable::from_lua(value, lua)?),
            "limit" => options.limit = usize::from_lua(value, lua)?,
            other => return Err(error(format!("{what}: unknown option \"{other}\""))),
        }
    }
    Ok(options)
}

fn escape_literal(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    for c in pattern.chars() {
        if "\\.^$*+?()[]{}|/".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn compile(what: &str, pattern: &str, options: &FindOptions) -> LuaResult<BacktrackingRegex> {
    if pattern.is_empty() {
        return Err(error(format!("{what}: pattern must not be empty")));
    }
    let literal;
    let source = if options.regex {
        pattern
    } else {
        literal = escape_literal(pattern);
        &literal
    };
    let flags = Flags {
        ignore_case: Some(options.ignore_case),
        multiline: true,
        ..Flags::default()
    };
    BacktrackingRegex::new(source, flags)
        .map_err(|e| error(format!("{what}: invalid pattern: {e:?}")))
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn collect(
    what: &str,
    buffer: &crate::buffer::TextBuffer,
    pattern: &str,
    options: &FindOptions,
) -> LuaResult<(String, Vec<Found>)> {
    let regex = compile(what, pattern, options)?;
    let text = text_of(buffer, 0..buffer.len());
    let bounds: Option<Range<usize>> = match &options.range {
        Some(range) => Some(span(buffer, range)?.chars),
        None => None,
    };
    let mut found = Vec::new();
    let (mut at_byte, mut at_char) = (0, 0);
    for captures in regex.captures_all(&text) {
        let whole = &captures.full_match;
        if found.len() >= options.limit {
            break;
        }
        let start_char = at_char + text[at_byte..whole.start].chars().count();
        let end_char = start_char + whole.as_str(&text).chars().count();
        (at_byte, at_char) = (whole.start, start_char);
        if bounds
            .as_ref()
            .is_some_and(|b| start_char < b.start || end_char > b.end)
        {
            continue;
        }
        if options.whole_word {
            let before = text[..whole.start].chars().next_back();
            let after = text[whole.end..].chars().next();
            if before.is_some_and(is_word) || after.is_some_and(is_word) {
                continue;
            }
        }
        found.push(Found {
            start: char_pos(buffer, start_char),
            stop: char_pos(buffer, end_char),
            captures,
        });
    }
    Ok((text, found))
}

fn match_table(lua: &Lua, text: &str, found: &Found) -> LuaResult<LuaTable> {
    let row = lua.create_table()?;
    row.set("start", pos_table(lua, found.start)?)?;
    row.set("stop", pos_table(lua, found.stop)?)?;
    row.set("text", found.captures.full_match.as_str(text))?;
    let captures = lua.create_table()?;
    for (index, capture) in found.captures.groups.iter().enumerate() {
        if let Some(capture) = capture {
            captures.raw_set(index + 1, capture.as_str(text))?;
        }
    }
    row.set("captures", captures)?;
    Ok(row)
}

pub(super) fn find(
    lua: &Lua,
    id: u64,
    pattern: &str,
    opts: Option<&LuaTable>,
) -> LuaResult<LuaTable> {
    let options = parse_options(lua, "b:find", opts)?;
    let (text, found) = read_open(lua, id, |_, snap| {
        collect("b:find", &snap.buffer, pattern, &options)
    })?;
    let rows = lua.create_table()?;
    for item in &found {
        rows.push(match_table(lua, &text, item)?)?;
    }
    Ok(rows)
}

fn expand(replacement: &str, text: &str, captures: &Captures) -> LuaResult<String> {
    let mut out = String::with_capacity(replacement.len());
    let mut chars = replacement.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(d @ '0'..='9') => {
                let index = usize::from(u8::try_from(d).expect("ASCII digit") - b'0');
                if index > captures.groups.len() {
                    return Err(error(format!("b:replace: no capture group {index}")));
                }
                if let Some(capture) = captures.as_str(text, index) {
                    out.push_str(capture);
                }
            }
            Some(other) => {
                return Err(error(format!(
                    "b:replace: invalid escape \"\\{other}\" in replacement"
                )))
            }
            None => return Err(error("b:replace: replacement ends with a lone backslash")),
        }
    }
    Ok(out)
}

pub(super) fn replace(
    lua: &Lua,
    id: u64,
    pattern: &str,
    replacement: &str,
    opts: Option<&LuaTable>,
) -> LuaResult<i64> {
    let options = parse_options(lua, "b:replace", opts)?;
    let (text, found) = read_open(lua, id, |_, snap| {
        collect("b:replace", &snap.buffer, pattern, &options)
    })?;
    let mut edits = Vec::with_capacity(found.len());
    for item in &found {
        let range = lua.create_table()?;
        range.set("start", pos_table(lua, item.start)?)?;
        range.set("stop", pos_table(lua, item.stop)?)?;
        let text = if options.regex {
            expand(replacement, &text, &item.captures)?
        } else {
            replacement.to_string()
        };
        edits.push((range, text));
    }
    queue_edits(lua, id, &edits)?;
    Ok(lua_int(edits.len()))
}
