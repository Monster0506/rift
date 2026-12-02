use super::super::services_tests::{exec_ok, load_as, make_host};
use super::*;
use crate::git::run_checked;
use crate::job_manager::jobs::git::PluginGitJob;
use crate::plugin::PluginGeneration;
use std::path::Path;

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    run_checked(root, &["init", "--initial-branch=main", "--quiet"]).unwrap();
    run_checked(root, &["config", "user.email", "test@example.com"]).unwrap();
    run_checked(root, &["config", "user.name", "Git Lua Test"]).unwrap();
    run_checked(root, &["config", "core.autocrlf", "false"]).unwrap();
    std::fs::write(root.join("one.txt"), "a\nb\nc\nd\ne").unwrap();
    run_checked(root, &["add", "one.txt"]).unwrap();
    run_checked(
        root,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "initial",
        ],
    )
    .unwrap();
    dir
}

fn set_repo(host: &LuaHost, root: &Path) {
    host.lua
        .globals()
        .set("repo", root.to_string_lossy().as_ref())
        .unwrap();
}

fn jobs(host: &LuaHost) -> Vec<PluginGitJob> {
    host.drain_tagged_mutations()
        .into_iter()
        .filter_map(|(owner, item)| match item {
            PluginMutation::Git { callback, request } => {
                Some(PluginGitJob::new(callback, owner, *request))
            }
            _ => None,
        })
        .collect()
}

fn complete(host: &LuaHost) {
    for job in jobs(host) {
        host.deliver_plugin_git(job.execute());
    }
}

#[test]
fn git_callbacks_deliver_typed_results_and_errors_after_dispatch() {
    let dir = repo();
    let root = dir.path();
    let host = make_host();
    set_repo(&host, root);
    std::fs::write(root.join("one.txt"), "modified\nb\nc\nd\ne").unwrap();
    std::fs::write(root.join("é file.txt"), "untracked").unwrap();
    exec_ok(
        &host,
        r#"
        received = {}
        local opts = { cwd = repo }
        local function save(key)
            return function(err, result)
                assert(received[key] == nil)
                received[key] = { error = err, value = result }
            end
        end
        rift.git.root(repo .. '/one.txt', save('root'))
        rift.git.branch(opts, save('branch'))
        rift.git.status(opts, save('status'))
        rift.git.log({ cwd = repo, limit = 1 }, save('log'))
        rift.git.blame(2, { cwd = repo, path = 'one.txt' }, save('blame'))
        rift.git.run({ 'status' }, opts, save('query'))
        rift.git.run({ 'rev-parse', '--verify', 'unknown-ref' }, opts, save('error'))
        rift.git.blame(999, { cwd = repo, path = 'one.txt' }, save('bad_row'))
        assert(next(received) == nil)
        assert(not pcall(rift.git.status, opts))
        assert(not pcall(rift.git.blame, 0, opts, save('unexpected')))
    "#,
    );
    complete(&host);
    exec_ok(
        &host,
        r#"
        assert(received.root.value:gsub('\\', '/') == repo:gsub('\\', '/'))
        local branch = received.branch.value
        assert(branch.head == 'main' and branch.ahead == 0 and branch.behind == 0)
        local entries = {}
        for _, entry in ipairs(received.status.value.entries) do entries[entry.path] = entry end
        assert(entries['one.txt'].is_unstaged and not entries['one.txt'].is_staged)
        assert(entries['one.txt'].worktree_state == 'modified')
        assert(entries['é file.txt'].kind == 'untracked')
        assert(received.log.value[1].sha == branch.oid)
        assert(received.log.value[1].author_email == 'test@example.com')
        assert(received.blame.value.content == 'b' and received.blame.value.final_line == 2)
        assert(received.blame.value.commit.summary == 'initial')
        assert(received.query.value.kind == 'status' and received.query.value.status.branch.oid == branch.oid)
        for _, field in ipairs({ 'error', 'bad_row' }) do
            assert(type(received[field].error) == 'string' and received[field].value == nil)
        end
    "#,
    );
}

#[test]
fn git_partial_stage_unstage_and_discard_preserve_unselected_lines_and_missing_newline() {
    let dir = repo();
    let root = dir.path();
    let host = make_host();
    set_repo(&host, root);
    std::fs::write(root.join("one.txt"), "A\nb\nc\nd\nE").unwrap();
    exec_ok(
        &host,
        r#"
        function save(err, hunks)
            assert(err == nil, err)
            assert(#hunks == 1)
            h = hunks[1]
        end
        function applied(err, ok)
            assert(err == nil, err)
            assert(ok == true)
        end
        rift.git.hunks({ cwd = repo }, save)
    "#,
    );
    complete(&host);
    exec_ok(
        &host,
        r#"
        assert(h.path == 'one.txt' and not h.staged)
        assert(h.lines[#h.lines].no_newline)
        assert(not pcall(h.select, h, { 0 }))
        local selected = {}
        for i, line in ipairs(h.lines) do
            if line.old_lineno == 1 or line.new_lineno == 1 then selected[#selected + 1] = i end
        end
        rift.git.stage_hunk(h:select(selected), applied)
    "#,
    );
    complete(&host);
    assert_eq!(
        run_checked(root, &["show", ":one.txt"]).unwrap(),
        "A\nb\nc\nd\ne"
    );
    exec_ok(&host, "rift.git.hunks({ cwd = repo, staged = true }, save)");
    complete(&host);
    exec_ok(&host, "assert(h.staged); rift.git.unstage_hunk(h, applied)");
    complete(&host);
    assert_eq!(
        run_checked(root, &["show", ":one.txt"]).unwrap(),
        "a\nb\nc\nd\ne"
    );
    exec_ok(&host, "rift.git.hunks({ cwd = repo }, save)");
    complete(&host);
    exec_ok(
        &host,
        r#"
        local selected = {}
        for i, line in ipairs(h.lines) do
            if line.old_lineno == 5 or line.new_lineno == 5 then selected[#selected + 1] = i end
        end
        rift.git.discard_hunk(h:select(selected), applied)
    "#,
    );
    complete(&host);
    assert_eq!(
        std::fs::read_to_string(root.join("one.txt")).unwrap(),
        "A\nb\nc\nd\ne"
    );
}

#[test]
fn git_completion_is_dropped_after_the_owner_generation_changes() {
    let dir = repo();
    let host = make_host();
    let path = dir.path().join("generation.lua");
    set_repo(&host, dir.path());
    let owner = super::super::plugin_identity(&path);
    let old = PluginGeneration::allocate(crate::plugin::PluginId::allocate());
    host.register_plugin_origin(&owner, old);
    load_as(
        &host,
        dir.path(),
        "generation.lua",
        "rift.git.root(repo, function() rift.notify('stale callback', 'info') end)",
    );
    let completion = jobs(&host).pop().unwrap().execute();
    assert_eq!(completion.owner, Some(old));
    let generation = PluginGeneration::allocate(old.plugin_id());
    host.shared
        .borrow_mut()
        .plugin_origins
        .insert(owner, generation);
    host.deliver_plugin_git(completion);
    assert!(!host.drain_mutations().iter().any(|mutation| matches!(mutation, PluginMutation::Notify { message, .. } if message.contains("stale callback"))));
}
