use super::LuaSharedState;
use crate::fs_backend::backend;
use mlua::prelude::*;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Instant;

const DEFAULT_MAX_BYTES: u64 = 16 * 1024 * 1024;
const DEFAULT_LIMIT: usize = 10_000;

type Outcome = Result<LuaValue, String>;
type Shared = Rc<RefCell<LuaSharedState>>;

fn error(message: impl Into<String>) -> LuaError {
    LuaError::RuntimeError(message.into())
}

fn check_options(opts: Option<&LuaTable>, allowed: &[&str], what: &str) -> LuaResult<()> {
    let Some(opts) = opts else {
        return Ok(());
    };
    for pair in opts.pairs::<String, LuaValue>() {
        let (key, _) = pair?;
        if !allowed.contains(&key.as_str()) {
            return Err(error(format!("{what}: unknown option \"{key}\"")));
        }
    }
    Ok(())
}

fn flag(opts: Option<&LuaTable>, name: &str) -> LuaResult<bool> {
    match opts {
        Some(opts) => Ok(opts.get::<Option<bool>>(name)?.unwrap_or(false)),
        None => Ok(false),
    }
}

fn split_callback(
    opts: Option<LuaValue>,
    callback: Option<LuaFunction>,
    what: &str,
) -> LuaResult<(Option<LuaTable>, Option<LuaFunction>)> {
    match opts {
        None | Some(LuaValue::Nil) => Ok((None, callback)),
        Some(LuaValue::Function(function)) if callback.is_none() => Ok((None, Some(function))),
        Some(LuaValue::Table(table)) => Ok((Some(table), callback)),
        Some(other) => Err(error(format!(
            "{what}: options must be a table, got {}",
            other.type_name()
        ))),
    }
}

fn finish(lua: &Lua, outcome: Outcome, callback: Option<LuaFunction>) -> LuaResult<LuaMultiValue> {
    let (err, value) = match outcome {
        Ok(value) => (LuaValue::Nil, value),
        Err(message) => (message.into_lua(lua)?, LuaValue::Nil),
    };
    let Some(callback) = callback else {
        return Ok(if err.is_nil() {
            LuaMultiValue::from_vec(vec![value])
        } else {
            LuaMultiValue::from_vec(vec![LuaValue::Nil, err])
        });
    };
    let deliver =
        lua.create_function(move |_, ()| callback.call::<()>((err.clone(), value.clone())))?;
    let defer: LuaFunction = lua.globals().get::<LuaTable>("rift")?.get("defer")?;
    defer.call::<()>(deliver)?;
    Ok(LuaMultiValue::new())
}

fn read(lua: &Lua, path: &str, opts: Option<&LuaTable>) -> LuaResult<Outcome> {
    check_options(opts, &["max_bytes"], "rift.fs.read")?;
    let max = match opts {
        Some(opts) => opts
            .get::<Option<u64>>("max_bytes")?
            .unwrap_or(DEFAULT_MAX_BYTES),
        None => DEFAULT_MAX_BYTES,
    };
    let limit = usize::try_from(max.saturating_add(1)).unwrap_or(usize::MAX);
    let bytes = match backend().read_file_prefix(Path::new(path), limit) {
        Ok(bytes) => bytes,
        Err(e) => return Ok(Err(e.message)),
    };
    if bytes.len() as u64 > max {
        return Err(error(format!(
            "rift.fs.read: {path} is larger than max_bytes ({max})"
        )));
    }
    Ok(Ok(LuaValue::String(lua.create_string(&bytes)?)))
}

fn write(path: &str, text: &[u8], opts: Option<&LuaTable>) -> LuaResult<Outcome> {
    check_options(opts, &["append", "atomic"], "rift.fs.write")?;
    let result = if flag(opts, "append")? {
        backend().append_file(Path::new(path), text)
    } else {
        backend().write_file(Path::new(path), text)
    };
    Ok(result
        .map(|()| LuaValue::Boolean(true))
        .map_err(|e| e.message))
}

fn kind_name(is_dir: bool) -> &'static str {
    if is_dir {
        "dir"
    } else {
        "file"
    }
}

fn list(lua: &Lua, dir: &str, opts: Option<&LuaTable>) -> LuaResult<Outcome> {
    check_options(opts, &["limit"], "rift.fs.list")?;
    let limit = match opts {
        Some(opts) => opts.get::<Option<usize>>("limit")?.unwrap_or(DEFAULT_LIMIT),
        None => DEFAULT_LIMIT,
    };
    let mut entries = match backend().list_children(Path::new(dir)) {
        Ok(entries) => entries,
        Err(e) => return Ok(Err(e.message)),
    };
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let rows = lua.create_table()?;
    for entry in entries.into_iter().take(limit) {
        let row = lua.create_table()?;
        let size = if entry.is_dir {
            0
        } else {
            backend()
                .stat(&Path::new(dir).join(&entry.name))
                .map_or(0, |stat| stat.size)
        };
        row.set("name", entry.name)?;
        row.set("kind", kind_name(entry.is_dir))?;
        row.set("size", size)?;
        rows.push(row)?;
    }
    Ok(Ok(LuaValue::Table(rows)))
}

fn stat(lua: &Lua, path: &str) -> LuaResult<Outcome> {
    match backend().stat(Path::new(path)) {
        Ok(stat) => {
            let row = lua.create_table()?;
            row.set("kind", kind_name(stat.is_dir))?;
            row.set("size", stat.size)?;
            Ok(Ok(LuaValue::Table(row)))
        }
        Err(e) => Ok(Err(e.message)),
    }
}

fn mkdir(path: &str, opts: Option<&LuaTable>) -> LuaResult<Outcome> {
    check_options(opts, &["parents"], "rift.fs.mkdir")?;
    let target = Path::new(path);
    if !flag(opts, "parents")? && backend().parent_dir_missing(target) {
        return Ok(Err(format!("parent directory of {path} is missing")));
    }
    Ok(backend()
        .create_dir(target)
        .map(|()| LuaValue::Boolean(true))
        .map_err(|e| e.message))
}

fn remove(path: &str, opts: Option<&LuaTable>) -> LuaResult<Outcome> {
    check_options(opts, &["recursive"], "rift.fs.remove")?;
    let target = Path::new(path);
    if !backend().path_exists(target) {
        return Ok(Err(format!("{path} does not exist")));
    }
    if backend().is_dir(target) && !flag(opts, "recursive")? {
        match backend().list_children(target) {
            Ok(children) if !children.is_empty() => {
                return Ok(Err(format!("{path} is not empty")));
            }
            Ok(_) => {}
            Err(e) => return Ok(Err(e.message)),
        }
    }
    Ok(backend()
        .delete_recursive(target)
        .map(|()| LuaValue::Boolean(true))
        .map_err(|e| e.message))
}

fn rename(from: &str, to: &str) -> Outcome {
    backend()
        .rename(Path::new(from), Path::new(to))
        .map(|()| LuaValue::Boolean(true))
        .map_err(|e| e.message)
}

fn glob_matches(pattern: &[char], text: &[char]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some(('*', rest)) if rest.first() == Some(&'*') => {
            let rest = &rest[1..];
            let rest = rest.strip_prefix(&['/']).unwrap_or(rest);
            (0..=text.len()).any(|skip| glob_matches(rest, &text[skip..]))
        }
        Some(('*', rest)) => {
            let reach = text.iter().position(|c| *c == '/').unwrap_or(text.len());
            (0..=reach).any(|skip| glob_matches(rest, &text[skip..]))
        }
        Some(('?', rest)) => {
            text.first().is_some_and(|c| *c != '/') && glob_matches(rest, &text[1..])
        }
        Some((literal, rest)) => text.first() == Some(literal) && glob_matches(rest, &text[1..]),
    }
}

fn walk(root: &Path, relative: &str, pattern: &[char], limit: usize, found: &mut Vec<String>) {
    if found.len() >= limit {
        return;
    }
    let Ok(mut children) = backend().list_children(&root.join(relative)) else {
        return;
    };
    children.sort_by(|a, b| a.name.cmp(&b.name));
    for child in children {
        if found.len() >= limit {
            return;
        }
        let name = if relative.is_empty() {
            child.name.clone()
        } else {
            format!("{relative}/{}", child.name)
        };
        let chars: Vec<char> = name.chars().collect();
        if glob_matches(pattern, &chars) {
            found.push(name.clone());
        }
        if child.is_dir {
            walk(root, &name, pattern, limit, found);
        }
    }
}

fn glob(lua: &Lua, pattern: &str, opts: Option<&LuaTable>) -> LuaResult<Outcome> {
    check_options(opts, &["cwd", "limit"], "rift.fs.glob")?;
    let limit = match opts {
        Some(opts) => opts.get::<Option<usize>>("limit")?.unwrap_or(DEFAULT_LIMIT),
        None => DEFAULT_LIMIT,
    };
    let root = match opts
        .map(|opts| opts.get::<Option<String>>("cwd"))
        .transpose()?
    {
        Some(Some(cwd)) => PathBuf::from(cwd),
        _ => match std::env::current_dir() {
            Ok(dir) => dir,
            Err(e) => return Ok(Err(e.to_string())),
        },
    };
    let normalized = pattern.replace('\\', "/");
    let chars: Vec<char> = normalized.chars().collect();
    let mut found = Vec::new();
    walk(&root, "", &chars, limit, &mut found);
    Ok(Ok(LuaValue::Table(lua.create_sequence_from(found)?)))
}

fn root_of(markers: &[String], from: Option<String>) -> Option<String> {
    let mut dir = match from {
        Some(from) => PathBuf::from(from),
        None => std::env::current_dir().ok()?,
    };
    if !backend().is_dir(&dir) {
        dir = dir.parent()?.to_path_buf();
    }
    loop {
        if markers
            .iter()
            .any(|marker| backend().path_exists(&dir.join(marker)))
        {
            return Some(dir.to_string_lossy().into_owned());
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn dirname(path: &str) -> String {
    path.rfind(['/', '\\'])
        .map_or_else(|| ".".to_string(), |at| path[..at].to_string())
}

fn joinpath(parts: &[String]) -> String {
    parts.join(std::path::MAIN_SEPARATOR_STR)
}

fn register_fs(lua: &Lua, api: &LuaTable) -> LuaResult<()> {
    let fs = lua.create_table()?;
    fs.set(
        "read",
        lua.create_function(
            |lua, (path, opts, cb): (String, Option<LuaValue>, Option<LuaFunction>)| {
                let (opts, cb) = split_callback(opts, cb, "rift.fs.read")?;
                let outcome = read(lua, &path, opts.as_ref())?;
                finish(lua, outcome, cb)
            },
        )?,
    )?;
    fs.set(
        "write",
        lua.create_function(
            |lua,
             (path, text, opts, cb): (
                String,
                LuaString,
                Option<LuaValue>,
                Option<LuaFunction>,
            )| {
                let (opts, cb) = split_callback(opts, cb, "rift.fs.write")?;
                let outcome = write(&path, &text.as_bytes(), opts.as_ref())?;
                finish(lua, outcome, cb)
            },
        )?,
    )?;
    fs.set(
        "list",
        lua.create_function(
            |lua, (dir, opts, cb): (String, Option<LuaValue>, Option<LuaFunction>)| {
                let (opts, cb) = split_callback(opts, cb, "rift.fs.list")?;
                let outcome = list(lua, &dir, opts.as_ref())?;
                finish(lua, outcome, cb)
            },
        )?,
    )?;
    fs.set(
        "stat",
        lua.create_function(|lua, (path, cb): (String, Option<LuaFunction>)| {
            let outcome = stat(lua, &path)?;
            finish(lua, outcome, cb)
        })?,
    )?;
    fs.set(
        "mkdir",
        lua.create_function(
            |lua, (path, opts, cb): (String, Option<LuaValue>, Option<LuaFunction>)| {
                let (opts, cb) = split_callback(opts, cb, "rift.fs.mkdir")?;
                let outcome = mkdir(&path, opts.as_ref())?;
                finish(lua, outcome, cb)
            },
        )?,
    )?;
    fs.set(
        "rename",
        lua.create_function(
            |lua, (from, to, cb): (String, String, Option<LuaFunction>)| {
                finish(lua, rename(&from, &to), cb)
            },
        )?,
    )?;
    fs.set(
        "remove",
        lua.create_function(
            |lua, (path, opts, cb): (String, Option<LuaValue>, Option<LuaFunction>)| {
                let (opts, cb) = split_callback(opts, cb, "rift.fs.remove")?;
                let outcome = remove(&path, opts.as_ref())?;
                finish(lua, outcome, cb)
            },
        )?,
    )?;
    fs.set(
        "glob",
        lua.create_function(
            |lua, (pattern, opts, cb): (String, Option<LuaValue>, Option<LuaFunction>)| {
                let (opts, cb) = split_callback(opts, cb, "rift.fs.glob")?;
                let outcome = glob(lua, &pattern, opts.as_ref())?;
                finish(lua, outcome, cb)
            },
        )?,
    )?;
    register_fs_paths(lua, &fs)?;
    api.set("fs", fs)
}

fn register_fs_paths(lua: &Lua, fs: &LuaTable) -> LuaResult<()> {
    fs.set(
        "cwd",
        lua.create_function(|_, ()| {
            std::env::current_dir()
                .map(|dir| dir.to_string_lossy().into_owned())
                .map_err(LuaError::external)
        })?,
    )?;
    fs.set(
        "chdir",
        lua.create_function(|_, _path: String| -> LuaResult<()> {
            Err(error("rift.fs.chdir is not supported yet"))
        })?,
    )?;
    fs.set(
        "watch",
        lua.create_function(|_, _args: LuaMultiValue| -> LuaResult<()> {
            Err(error("rift.fs.watch is not supported yet"))
        })?,
    )?;
    fs.set(
        "exists",
        lua.create_function(|_, path: String| Ok(backend().stat(Path::new(&path)).is_ok()))?,
    )?;
    fs.set(
        "root",
        lua.create_function(|_, (markers, from): (LuaValue, Option<String>)| {
            let markers = match markers {
                LuaValue::String(marker) => vec![marker.to_str()?.to_string()],
                LuaValue::Table(list) => {
                    list.sequence_values::<String>().collect::<LuaResult<_>>()?
                }
                other => {
                    return Err(error(format!(
                        "rift.fs.root: markers must be a string or a list, got {}",
                        other.type_name()
                    )))
                }
            };
            Ok(root_of(&markers, from))
        })?,
    )?;
    fs.set(
        "basename",
        lua.create_function(|_, path: String| Ok(basename(&path).to_string()))?,
    )?;
    fs.set(
        "dirname",
        lua.create_function(|_, path: String| Ok(dirname(&path)))?,
    )?;
    fs.set(
        "joinpath",
        lua.create_function(|_, parts: LuaVariadic<String>| Ok(joinpath(&parts)))?,
    )?;
    Ok(())
}

fn register_env(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    let env = lua.create_table()?;
    let sh = Rc::clone(shared);
    env.set(
        "get",
        lua.create_function(move |_, name: String| {
            if let Some(over) = sh.borrow().env_overrides.get(&name) {
                return Ok(over.clone());
            }
            Ok(std::env::var(&name).ok())
        })?,
    )?;
    let sh = Rc::clone(shared);
    env.set(
        "all",
        lua.create_function(move |lua, ()| {
            let all = lua.create_table()?;
            for (key, value) in std::env::vars() {
                all.set(key, value)?;
            }
            for (key, value) in &sh.borrow().env_overrides {
                all.set(key.as_str(), value.as_deref())?;
            }
            Ok(all)
        })?,
    )?;
    let sh = Rc::clone(shared);
    env.set(
        "set",
        lua.create_function(move |_, (name, value): (String, Option<String>)| {
            if name.is_empty() || name.contains('=') {
                return Err(error(format!("rift.env.set: invalid name \"{name}\"")));
            }
            sh.borrow_mut().env_overrides.insert(name, value);
            Ok(())
        })?,
    )?;
    api.set("env", env)
}

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

fn hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .or_else(|_| std::fs::read_to_string("/etc/hostname").map(|s| s.trim().to_string()))
        .unwrap_or_else(|_| "unknown".to_string())
}

fn open_target(target: &str) -> std::io::Result<()> {
    let mut command = if cfg!(target_os = "windows") {
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "start", ""]);
        command
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else {
        std::process::Command::new("xdg-open")
    };
    command
        .arg(target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

fn register_sys(lua: &Lua, api: &LuaTable) -> LuaResult<()> {
    LazyLock::force(&START);
    let sys = lua.create_table()?;
    sys.set(
        "info",
        lua.create_function(|lua, ()| {
            let info = lua.create_table()?;
            info.set("os", std::env::consts::OS)?;
            info.set("arch", std::env::consts::ARCH)?;
            info.set("hostname", hostname())?;
            Ok(info)
        })?,
    )?;
    sys.set(
        "open",
        lua.create_function(|lua, target: String| {
            let outcome = open_target(&target)
                .map(|()| LuaValue::Boolean(true))
                .map_err(|e| e.to_string());
            finish(lua, outcome, None)
        })?,
    )?;
    sys.set(
        "now",
        lua.create_function(|_, ()| {
            Ok(u64::try_from(START.elapsed().as_millis()).unwrap_or(u64::MAX))
        })?,
    )?;
    api.set("sys", sys)
}

pub(super) fn register(lua: &Lua, api: &LuaTable, shared: &Shared) -> LuaResult<()> {
    register_fs(lua, api)?;
    register_env(lua, api, shared)?;
    register_sys(lua, api)
}
