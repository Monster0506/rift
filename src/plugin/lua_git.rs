use super::{LuaHost, LuaSharedState, NEXT_JOB_ID};
use crate::git::blame::BlameLine;
use crate::git::diff::{DiffLineKind, Hunk};
use crate::git::log::CommitSummary;
use crate::git::query::GitOutput;
use crate::git::status::{BranchInfo, EntryKind, FileState, StatusEntry, StatusSnapshot};
use crate::job_manager::jobs::git::{
    PluginGitCommand, PluginGitHunk, PluginGitOutput, PluginGitRequest, PluginGitResult,
};
use crate::plugin::PluginMutation;
use mlua::prelude::*;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{atomic::Ordering, Arc};

const CALLBACKS: &str = "rift.git.callbacks";
const JOB_QUOTA: usize = 16;

type OptionsBuilder = fn(&LuaTable) -> LuaResult<PluginGitCommand>;

impl LuaHost {
    pub(super) fn register_git(
        lua: &Lua,
        api: &LuaTable,
        shared: &Rc<RefCell<LuaSharedState>>,
    ) -> LuaResult<()> {
        lua.set_named_registry_value(CALLBACKS, lua.create_table()?)?;
        let git = lua.create_table()?;
        let state = Rc::clone(shared);
        git.set(
            "root",
            lua.create_function(move |lua, (path, cb): (LuaValue, Option<LuaFunction>)| {
                let (path, callback) = trailing_callback(path, cb, "root")?;
                let path = lua
                    .unpack::<Option<LuaString>>(path)?
                    .map(|path| lua_path(&path))
                    .transpose()?;
                let cwd = active_path(&state.borrow());
                enqueue(
                    lua,
                    &state,
                    callback,
                    PluginGitRequest {
                        cwd,
                        path,
                        command: PluginGitCommand::Root,
                    },
                )
            })?,
        )?;
        register_queries(lua, &git, shared)?;
        register_hunk_actions(lua, &git, shared)?;
        api.set("git", git)
    }

    pub(super) fn clear_git_callbacks(lua: &Lua, owner: &str) -> LuaResult<()> {
        let callbacks: LuaTable = lua.named_registry_value(CALLBACKS)?;
        for entry in callbacks.pairs::<u64, LuaTable>() {
            let (id, value) = entry?;
            if Self::entry_plugin(&value).as_deref() == Some(owner) {
                callbacks.raw_set(id, LuaNil)?;
            }
        }
        Ok(())
    }

    pub(in crate::plugin) fn deliver_plugin_git(&self, completion: PluginGitResult) {
        let result = self
            .lua
            .named_registry_value::<LuaTable>(CALLBACKS)
            .and_then(|callbacks| {
                let entry = callbacks.raw_get::<Option<LuaTable>>(completion.callback)?;
                callbacks.raw_set(completion.callback, LuaNil)?;
                Ok(entry)
            });
        let entry = match result {
            Ok(Some(entry)) => entry,
            Ok(None) => return,
            Err(error) => {
                self.report_error(None, "rift.git", &error);
                return;
            }
        };
        let owner = Self::entry_plugin(&entry);
        let current_generation = owner
            .as_ref()
            .and_then(|name| self.shared.borrow().plugin_origins.get(name).copied());
        if current_generation != completion.owner || self.is_disabled(owner.as_deref()) {
            return;
        }
        if let Err(error) = self.call_plugin(owner.as_deref(), Self::AUTO_DISPATCH_BUDGET, || {
            let callback: LuaFunction = entry.raw_get("callback")?;
            match completion.result {
                Ok(output) => callback.call::<()>((LuaNil, result_value(&self.lua, output)?)),
                Err(error) => callback.call::<()>((error, LuaNil)),
            }
        }) {
            self.report_error(owner.as_deref(), "rift.git", &error);
        }
    }
}

type GitState = Rc<RefCell<LuaSharedState>>;

fn register_queries(lua: &Lua, git: &LuaTable, shared: &GitState) -> LuaResult<()> {
    let builders: [(&str, OptionsBuilder); 4] = [
        ("branch", |_| Ok(PluginGitCommand::Branch)),
        ("status", |opts| {
            Ok(PluginGitCommand::Status {
                ignored: opts.get::<Option<bool>>("ignored")?.unwrap_or(false),
            })
        }),
        ("hunks", |opts| {
            let staged = opts.get::<Option<bool>>("staged")?.unwrap_or(false);
            let untracked = opts.get::<Option<bool>>("untracked")?.unwrap_or(false);
            if staged && untracked {
                return Err(misuse(
                    "hunks",
                    "staged and untracked are mutually exclusive",
                ));
            }
            Ok(PluginGitCommand::Hunks {
                staged,
                context: opts.get::<Option<u32>>("context")?.unwrap_or(3),
                untracked,
            })
        }),
        ("log", |opts| {
            Ok(PluginGitCommand::Log {
                limit: opts.get("limit")?,
                rev: revision(opts, "log")?,
            })
        }),
    ];
    for (name, build) in builders {
        let state = Rc::clone(shared);
        git.set(
            name,
            lua.create_function(move |lua, (opts, cb): (LuaValue, Option<LuaFunction>)| {
                let (opts, callback) = options_callback(lua, opts, cb, name)?;
                let command = build(&opts)?;
                let request = request_from_options(&state, &opts, command)?;
                if matches!(
                    request.command,
                    PluginGitCommand::Hunks {
                        untracked: true,
                        ..
                    }
                ) && request.path.is_none()
                {
                    return Err(misuse(name, "untracked hunks need a file path"));
                }
                enqueue(lua, &state, callback, request)
            })?,
        )?;
    }
    let state = Rc::clone(shared);
    git.set(
        "blame",
        lua.create_function(
            move |lua, (row, opts, cb): (u32, LuaValue, Option<LuaFunction>)| {
                if row == 0 {
                    return Err(misuse("blame", "row must be at least 1"));
                }
                let (opts, callback) = options_callback(lua, opts, cb, "blame")?;
                let command = PluginGitCommand::Blame {
                    row,
                    rev: revision(&opts, "blame")?,
                };
                let request = request_from_options(&state, &opts, command)?;
                enqueue(lua, &state, callback, request)
            },
        )?,
    )?;
    let state = Rc::clone(shared);
    git.set(
        "run",
        lua.create_function(
            move |lua, (args, opts, cb): (Vec<String>, LuaValue, Option<LuaFunction>)| {
                if args.is_empty() || args.iter().any(|arg| arg.contains('\0')) {
                    return Err(misuse(
                        "run",
                        "expected a nonempty argument list with no NUL bytes",
                    ));
                }
                let (opts, callback) = options_callback(lua, opts, cb, "run")?;
                let request = request_from_options(&state, &opts, PluginGitCommand::Run(args))?;
                enqueue(lua, &state, callback, request)
            },
        )?,
    )?;
    Ok(())
}

fn register_hunk_actions(lua: &Lua, git: &LuaTable, shared: &GitState) -> LuaResult<()> {
    for (name, staged, cached, reverse) in [
        ("stage_hunk", false, true, false),
        ("unstage_hunk", true, true, true),
        ("discard_hunk", false, false, true),
    ] {
        let state = Rc::clone(shared);
        git.set(
            name,
            lua.create_function(
                move |lua, (entry, callback): (LuaAnyUserData, LuaFunction)| {
                    let entry = entry.borrow::<GitHunk>()?;
                    if entry.hunk.staged != staged {
                        return Err(misuse(
                            name,
                            if staged {
                                "expected a staged hunk"
                            } else {
                                "expected an unstaged hunk"
                            },
                        ));
                    }
                    let command = PluginGitCommand::Apply {
                        hunk: Arc::clone(&entry.hunk),
                        selected: entry.selected.clone(),
                        cached,
                        reverse,
                    };
                    enqueue(
                        lua,
                        &state,
                        callback,
                        PluginGitRequest {
                            cwd: None,
                            path: None,
                            command,
                        },
                    )
                },
            )?,
        )?;
    }
    Ok(())
}

fn misuse(name: &str, msg: &str) -> LuaError {
    LuaError::RuntimeError(format!("rift.git.{name}: {msg}"))
}

fn trailing_callback(
    value: LuaValue,
    callback: Option<LuaFunction>,
    name: &str,
) -> LuaResult<(LuaValue, LuaFunction)> {
    if let Some(callback) = callback {
        return Ok((value, callback));
    }
    if let LuaValue::Function(callback) = value {
        return Ok((LuaNil, callback));
    }
    Err(misuse(name, "a callback is required"))
}

fn options_callback(
    lua: &Lua,
    value: LuaValue,
    callback: Option<LuaFunction>,
    name: &str,
) -> LuaResult<(LuaTable, LuaFunction)> {
    let (opts, callback) = trailing_callback(value, callback, name)?;
    let opts = if opts.is_nil() {
        lua.create_table()?
    } else {
        lua.unpack(opts)?
    };
    Ok((opts, callback))
}

fn revision(opts: &LuaTable, name: &str) -> LuaResult<Option<String>> {
    let rev: Option<String> = opts.raw_get("rev")?;
    if rev
        .as_ref()
        .is_some_and(|rev| rev.is_empty() || rev.starts_with('-') || rev.contains('\0'))
    {
        return Err(misuse(name, "invalid revision"));
    }
    Ok(rev)
}

fn lua_path(path: &LuaString) -> LuaResult<PathBuf> {
    let text = path.to_str()?;
    if text.is_empty() || text.contains('\0') {
        return Err(LuaError::RuntimeError("invalid Git path".into()));
    }
    Ok(PathBuf::from(text.as_ref()))
}

fn active_path(shared: &LuaSharedState) -> Option<PathBuf> {
    shared
        .buf_list
        .iter()
        .find(|entry| entry.id == shared.buf_id)
        .and_then(|entry| entry.path.as_deref())
        .map(PathBuf::from)
}

fn request_from_options(
    shared: &RefCell<LuaSharedState>,
    opts: &LuaTable,
    command: PluginGitCommand,
) -> LuaResult<PluginGitRequest> {
    let mut path = opts
        .raw_get::<Option<LuaString>>("path")?
        .map(|path| lua_path(&path))
        .transpose()?;
    let mut cwd = opts
        .raw_get::<Option<LuaString>>("cwd")?
        .map(|path| lua_path(&path))
        .transpose()?;
    if matches!(command, PluginGitCommand::Blame { .. }) && path.is_none() {
        path = active_path(&shared.borrow());
    }
    if cwd.is_none() && !path.as_ref().is_some_and(|path| path.is_absolute()) {
        cwd = active_path(&shared.borrow());
    }
    Ok(PluginGitRequest { cwd, path, command })
}

fn enqueue(
    lua: &Lua,
    shared: &RefCell<LuaSharedState>,
    callback: LuaFunction,
    request: PluginGitRequest,
) -> LuaResult<()> {
    let owner = shared.borrow().current_plugin.clone();
    let callbacks: LuaTable = lua.named_registry_value(CALLBACKS)?;
    let running = count_owner(&callbacks, owner.as_deref())?
        + count_owner(
            &lua.globals().raw_get::<LuaTable>("_rift_jobs")?,
            owner.as_deref(),
        )?;
    if running >= JOB_QUOTA {
        return Err(LuaError::RuntimeError(format!(
            "job quota exceeded ({JOB_QUOTA} per plugin)"
        )));
    }
    let id = NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed);
    let entry = lua.create_table()?;
    entry.raw_set("callback", callback)?;
    entry.raw_set("plugin", owner.as_deref())?;
    callbacks.raw_set(id, entry)?;
    shared.borrow_mut().mutations.push(PluginMutation::Git {
        callback: id,
        request: Box::new(request),
    });
    Ok(())
}

fn count_owner(callbacks: &LuaTable, owner: Option<&str>) -> LuaResult<usize> {
    callbacks
        .pairs::<LuaValue, LuaTable>()
        .try_fold(0, |count, entry| {
            Ok(count + usize::from(LuaHost::entry_plugin(&entry?.1).as_deref() == owner))
        })
}

struct GitHunk {
    hunk: Arc<PluginGitHunk>,
    selected: Option<HashSet<usize>>,
}

impl mlua::UserData for GitHunk {
    fn add_fields<F: mlua::UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("root", |_, entry| {
            Ok(entry.hunk.root.to_string_lossy().into_owned())
        });
        fields.add_field_method_get("path", |_, entry| {
            Ok(entry.hunk.path.to_string_lossy().into_owned())
        });
        fields.add_field_method_get("staged", |_, entry| Ok(entry.hunk.staged));
        fields.add_field_method_get("old_start", |_, entry| Ok(entry.hunk.hunk.old_start));
        fields.add_field_method_get("old_lines", |_, entry| Ok(entry.hunk.hunk.old_lines));
        fields.add_field_method_get("new_start", |_, entry| Ok(entry.hunk.hunk.new_start));
        fields.add_field_method_get("new_lines", |_, entry| Ok(entry.hunk.hunk.new_lines));
        fields.add_field_method_get("header", |_, entry| Ok(entry.hunk.hunk.header.clone()));
        fields.add_field_method_get("lines", |lua, entry| hunk_lines(lua, &entry.hunk.hunk));
    }

    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("select", |_, entry, indices: Vec<usize>| {
            if indices.is_empty() {
                return Err(misuse("hunks", "select at least one changed line"));
            }
            let mut selected = HashSet::with_capacity(indices.len());
            for row in indices {
                let Some(index) = row.checked_sub(1) else {
                    return Err(misuse("hunks", "line indices are 1-based"));
                };
                if !entry
                    .hunk
                    .hunk
                    .lines
                    .get(index)
                    .is_some_and(|line| line.kind != DiffLineKind::Context)
                {
                    return Err(misuse("hunks", "line index must identify a changed line"));
                }
                selected.insert(index);
            }
            Ok(Self {
                hunk: Arc::clone(&entry.hunk),
                selected: Some(selected),
            })
        });
    }
}

fn hunk_lines(lua: &Lua, hunk: &Hunk) -> LuaResult<LuaTable> {
    sequence(lua, &hunk.lines, |line| {
        let t = lua.create_table()?;
        t.raw_set(
            "kind",
            match line.kind {
                DiffLineKind::Context => "context",
                DiffLineKind::Addition => "addition",
                DiffLineKind::Deletion => "deletion",
            },
        )?;
        t.raw_set("content", line.content.as_str())?;
        t.raw_set("old_lineno", line.old_lineno)?;
        t.raw_set("new_lineno", line.new_lineno)?;
        t.raw_set("no_newline", line.no_newline)?;
        Ok(t)
    })
}

fn sequence<T, V: mlua::IntoLua>(
    lua: &Lua,
    values: impl IntoIterator<Item = T, IntoIter: ExactSizeIterator>,
    to_lua: impl Fn(T) -> LuaResult<V>,
) -> LuaResult<LuaTable> {
    let values = values.into_iter();
    let t = lua.create_table_with_capacity(values.len(), 0)?;
    for (i, value) in values.enumerate() {
        t.raw_set(i + 1, to_lua(value)?)?;
    }
    Ok(t)
}

fn result_value(lua: &Lua, output: PluginGitOutput) -> LuaResult<LuaValue> {
    match output {
        PluginGitOutput::Root(path) => Ok(LuaValue::String(
            lua.create_string(path.to_string_lossy().as_bytes())?,
        )),
        PluginGitOutput::Branch(branch) => branch_table(lua, &branch).map(LuaValue::Table),
        PluginGitOutput::Status {
            snapshot,
            head_subject,
        } => status_table(lua, &snapshot, head_subject.as_deref()).map(LuaValue::Table),
        PluginGitOutput::Log(log) => {
            sequence(lua, &log, |commit| commit_table(lua, commit)).map(LuaValue::Table)
        }
        PluginGitOutput::Hunks(hunks) => sequence(lua, hunks, |hunk| {
            lua.create_userdata(GitHunk {
                hunk: Arc::new(hunk),
                selected: None,
            })
        })
        .map(LuaValue::Table),
        PluginGitOutput::Blame(blame) => blame_table(lua, &blame).map(LuaValue::Table),
        PluginGitOutput::Query(query) => query_table(lua, query).map(LuaValue::Table),
        PluginGitOutput::Applied => Ok(LuaValue::Boolean(true)),
    }
}

fn branch_table(lua: &Lua, branch: &BranchInfo) -> LuaResult<LuaTable> {
    let t = lua.create_table()?;
    t.raw_set("oid", branch.oid.as_deref())?;
    t.raw_set("head", branch.head.as_deref())?;
    t.raw_set("upstream", branch.upstream.as_deref())?;
    t.raw_set("ahead", branch.ahead)?;
    t.raw_set("behind", branch.behind)?;
    Ok(t)
}

const fn file_state(state: FileState) -> &'static str {
    match state {
        FileState::Unmodified => "unmodified",
        FileState::Modified => "modified",
        FileState::TypeChanged => "type_changed",
        FileState::Added => "added",
        FileState::Deleted => "deleted",
        FileState::Renamed => "renamed",
        FileState::Copied => "copied",
        FileState::UpdatedUnmerged => "updated_unmerged",
    }
}

fn status_entry(lua: &Lua, entry: &StatusEntry) -> LuaResult<LuaTable> {
    let t = lua.create_table()?;
    t.raw_set("path", entry.path.to_string_lossy().as_ref())?;
    if let Some(path) = &entry.orig_path {
        t.raw_set("orig_path", path.to_string_lossy().as_ref())?;
    }
    t.raw_set("index_state", file_state(entry.index_state))?;
    t.raw_set("worktree_state", file_state(entry.worktree_state))?;
    t.raw_set("is_staged", entry.is_staged())?;
    t.raw_set("is_unstaged", entry.is_unstaged())?;
    t.raw_set(
        "kind",
        match &entry.kind {
            EntryKind::Ordinary => "ordinary",
            EntryKind::RenamedOrCopied { score } => {
                t.raw_set("score", score.as_str())?;
                "renamed_or_copied"
            }
            EntryKind::Unmerged => "unmerged",
            EntryKind::Untracked => "untracked",
            EntryKind::Ignored => "ignored",
        },
    )?;
    Ok(t)
}

fn status_table(lua: &Lua, status: &StatusSnapshot, subject: Option<&str>) -> LuaResult<LuaTable> {
    let t = lua.create_table()?;
    t.raw_set("branch", branch_table(lua, &status.branch)?)?;
    t.raw_set(
        "entries",
        sequence(lua, &status.entries, |entry| status_entry(lua, entry))?,
    )?;
    t.raw_set("head_subject", subject)?;
    Ok(t)
}

fn commit_table(lua: &Lua, commit: &CommitSummary) -> LuaResult<LuaTable> {
    let t = lua.create_table()?;
    t.raw_set("sha", commit.sha.as_str())?;
    t.raw_set("short_sha", commit.short_sha.as_str())?;
    t.raw_set("author_name", commit.author_name.as_str())?;
    t.raw_set("author_email", commit.author_email.as_str())?;
    t.raw_set("author_time", commit.author_time)?;
    t.raw_set("subject", commit.subject.as_str())?;
    t.raw_set("body", commit.body.as_str())?;
    t.raw_set(
        "parents",
        lua.create_sequence_from(commit.parents.iter().map(String::as_str))?,
    )?;
    Ok(t)
}

fn blame_table(lua: &Lua, blame: &BlameLine) -> LuaResult<LuaTable> {
    let t = lua.create_table()?;
    let commit = lua.create_table()?;
    let data = &blame.commit;
    commit.raw_set("sha", data.sha.as_str())?;
    commit.raw_set("author", data.author.as_str())?;
    commit.raw_set("author_mail", data.author_mail.as_str())?;
    commit.raw_set("author_time", data.author_time)?;
    commit.raw_set("author_tz", data.author_tz.as_str())?;
    commit.raw_set("committer", data.committer.as_str())?;
    commit.raw_set("committer_mail", data.committer_mail.as_str())?;
    commit.raw_set("committer_time", data.committer_time)?;
    commit.raw_set("committer_tz", data.committer_tz.as_str())?;
    commit.raw_set("summary", data.summary.as_str())?;
    commit.raw_set("boundary", data.boundary)?;
    if let Some((sha, path)) = &data.previous {
        let previous = lua.create_table()?;
        previous.raw_set("sha", sha.as_str())?;
        previous.raw_set("path", path.as_str())?;
        commit.raw_set("previous", previous)?;
    }
    t.raw_set("commit", commit)?;
    t.raw_set("orig_line", blame.orig_line)?;
    t.raw_set("final_line", blame.final_line)?;
    t.raw_set("content", blame.content.as_str())?;
    Ok(t)
}

fn query_table(lua: &Lua, output: GitOutput) -> LuaResult<LuaTable> {
    let t = lua.create_table()?;
    match output {
        GitOutput::Status {
            snapshot,
            head_subject,
        } => {
            t.raw_set("kind", "status")?;
            t.raw_set(
                "status",
                status_table(lua, &snapshot, head_subject.as_deref())?,
            )?;
        }
        GitOutput::Log(commits) => {
            t.raw_set("kind", "log")?;
            t.raw_set(
                "commits",
                sequence(lua, &commits, |commit| commit_table(lua, commit))?,
            )?;
        }
        GitOutput::Blame(lines) => {
            t.raw_set("kind", "blame")?;
            t.raw_set(
                "lines",
                sequence(lua, &lines, |line| blame_table(lua, line))?,
            )?;
        }
        GitOutput::Diff(_) => unreachable!(),
        GitOutput::Text { text, success } => {
            t.raw_set("kind", "text")?;
            t.raw_set("text", text)?;
            t.raw_set("success", success)?;
        }
    }
    Ok(t)
}

#[cfg(test)]
#[path = "lua_git_tests.rs"]
mod tests;
