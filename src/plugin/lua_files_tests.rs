use super::*;

fn host() -> LuaHost {
    LuaHost::new().expect("LuaHost::new failed")
}

fn lua_path(path: &std::path::Path) -> String {
    format!("{:?}", path.to_string_lossy().replace('\\', "/"))
}

fn run(host: &LuaHost, code: &str) {
    let error = host.exec(code);
    assert!(error.is_none(), "{error:?}");
}

#[test]
fn fs_write_read_and_append_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let file = lua_path(&dir.path().join("a.txt"));
    let host = host();
    run(
        &host,
        &format!(
            "assert(rift.fs.write({file}, 'one') == true)
             assert(rift.fs.write({file}, '\\ntwo', {{ append = true }}) == true)
             assert(rift.fs.read({file}) == 'one\\ntwo')
             local st = rift.fs.stat({file})
             assert(st.kind == 'file' and st.size == 7)
             assert(rift.fs.exists({file}))"
        ),
    );
}

#[test]
fn fs_read_failure_is_nil_and_an_error_message() {
    let dir = tempfile::tempdir().unwrap();
    let missing = lua_path(&dir.path().join("missing.txt"));
    let host = host();
    run(
        &host,
        &format!(
            "local text, err = rift.fs.read({missing})
             assert(text == nil and type(err) == 'string' and #err > 0)
             assert(not rift.fs.exists({missing}))
             local st, serr = rift.fs.stat({missing})
             assert(st == nil and type(serr) == 'string')"
        ),
    );
}

#[test]
fn fs_read_raises_past_max_bytes_and_rejects_unknown_options() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big.txt");
    std::fs::write(&file, "0123456789").unwrap();
    let file = lua_path(&file);
    let host = host();
    run(
        &host,
        &format!(
            "assert(rift.fs.read({file}, {{ max_bytes = 10 }}) == '0123456789')
             local ok, err = pcall(rift.fs.read, {file}, {{ max_bytes = 9 }})
             assert(not ok and tostring(err):find('max_bytes'), tostring(err))
             local ok2, err2 = pcall(rift.fs.read, {file}, {{ bogus = 1 }})
             assert(not ok2 and tostring(err2):find('unknown option'), tostring(err2))"
        ),
    );
}

#[test]
fn fs_list_mkdir_rename_and_remove() {
    let dir = tempfile::tempdir().unwrap();
    let root = lua_path(dir.path());
    let host = host();
    run(
        &host,
        &format!(
            "local root = {root}
             assert(rift.fs.mkdir(root .. '/a/b/c', {{ parents = true }}) == true)
             local nested, nerr = rift.fs.mkdir(root .. '/x/y')
             assert(nested == nil and nerr:find('missing'), tostring(nerr))
             assert(rift.fs.write(root .. '/a/f.txt', 'abc'))
             local rows = rift.fs.list(root .. '/a')
             assert(#rows == 2)
             assert(rows[1].name == 'b' and rows[1].kind == 'dir')
             assert(rows[2].name == 'f.txt' and rows[2].kind == 'file' and rows[2].size == 3)
             assert(#rift.fs.list(root .. '/a', {{ limit = 1 }}) == 1)
             assert(rift.fs.rename(root .. '/a/f.txt', root .. '/a/g.txt') == true)
             assert(rift.fs.exists(root .. '/a/g.txt') and not rift.fs.exists(root .. '/a/f.txt'))
             local refused, rerr = rift.fs.remove(root .. '/a')
             assert(refused == nil and rerr:find('not empty'), tostring(rerr))
             assert(rift.fs.remove(root .. '/a', {{ recursive = true }}) == true)
             assert(not rift.fs.exists(root .. '/a'))
             local gone, gerr = rift.fs.remove(root .. '/a')
             assert(gone == nil and gerr:find('does not exist'), tostring(gerr))"
        ),
    );
}

#[test]
fn fs_callback_variants_deliver_after_the_call_returns() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cb.txt");
    std::fs::write(&file, "hello").unwrap();
    let file = lua_path(&file);
    let missing = lua_path(&dir.path().join("none.txt"));
    let host = host();
    run(
        &host,
        &format!(
            "_G.results = {{}}
             local returned = rift.fs.read({file}, function(err, text)
               table.insert(_G.results, {{ err = err, text = text }})
             end)
             assert(returned == nil)
             rift.fs.read({missing}, {{}}, function(err, text)
               table.insert(_G.results, {{ err = err, text = text }})
             end)
             assert(#_G.results == 0)"
        ),
    );
    assert!(host.fire_due_timers(crate::time::Instant::now()));
    run(
        &host,
        "assert(#_G.results == 2)
         assert(_G.results[1].err == nil and _G.results[1].text == 'hello')
         assert(type(_G.results[2].err) == 'string' and _G.results[2].text == nil)",
    );
}

#[test]
fn fs_glob_matches_patterns_under_a_directory_and_honors_limit() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src/deep")).unwrap();
    std::fs::write(dir.path().join("a.txt"), "").unwrap();
    std::fs::write(dir.path().join("b.md"), "").unwrap();
    std::fs::write(dir.path().join("src/m.lua"), "").unwrap();
    std::fs::write(dir.path().join("src/deep/n.lua"), "").unwrap();
    let root = lua_path(dir.path());
    let host = host();
    run(
        &host,
        &format!(
            "local opts = {{ cwd = {root} }}
             assert(table.concat(rift.fs.glob('*.txt', opts), ',') == 'a.txt')
             assert(table.concat(rift.fs.glob('**/*.lua', opts), ',') == 'src/deep/n.lua,src/m.lua')
             assert(table.concat(rift.fs.glob('src/*.lua', opts), ',') == 'src/m.lua')
             assert(#rift.fs.glob('**/*.lua', {{ cwd = {root}, limit = 1 }}) == 1)
             assert(#rift.fs.glob('?.md', opts) == 1)"
        ),
    );
}

#[test]
fn fs_root_walks_up_to_the_nearest_marker() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("proj/src/inner")).unwrap();
    std::fs::write(dir.path().join("proj/marker.toml"), "").unwrap();
    let root = dir.path().join("proj");
    let from = lua_path(&root.join("src/inner"));
    let host = host();
    run(
        &host,
        &format!(
            "local found = rift.fs.root({{ 'missing.none', 'marker.toml' }}, {from})
             assert(found:gsub('\\\\', '/'):match('proj$'), tostring(found))
             assert(rift.fs.root('nothing.at.all.zzz', {from}) == nil)"
        ),
    );
}

#[test]
fn fs_path_helpers_follow_the_documented_conventions() {
    let host = host();
    run(
        &host,
        "assert(rift.fs.basename('a/b/c.txt') == 'c.txt')
         assert(rift.fs.basename('a\\\\c.txt') == 'c.txt')
         assert(rift.fs.dirname('a/b/c.txt') == 'a/b')
         assert(rift.fs.dirname('c.txt') == '.')
         local sep = package.config:sub(1, 1)
         assert(rift.fs.joinpath('a', 'b', 'c') == 'a' .. sep .. 'b' .. sep .. 'c')",
    );
}

#[test]
fn fs_chdir_reports_errors_and_watch_is_absent() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "x").unwrap();
    let host = host();
    run(
        &host,
        &format!(
            "local ok = pcall(rift.fs.chdir, {})
             assert(not ok)
             local ok = pcall(rift.fs.chdir, 'no-such-directory-here')
             assert(not ok)
             assert(rift.fs.watch == nil)",
            lua_path(&file)
        ),
    );
}

#[test]
fn env_set_overrides_get_and_all_and_validates_names() {
    let host = host();
    run(
        &host,
        "assert(rift.env.get('RIFT_PLUGIN_TEST_UNSET_VAR') == nil)
         rift.env.set('RIFT_PLUGIN_TEST_VAR', 'x')
         assert(rift.env.get('RIFT_PLUGIN_TEST_VAR') == 'x')
         assert(rift.env.all().RIFT_PLUGIN_TEST_VAR == 'x')
         rift.env.set('RIFT_PLUGIN_TEST_VAR', nil)
         assert(rift.env.get('RIFT_PLUGIN_TEST_VAR') == nil)
         assert(not pcall(rift.env.set, 'A=B', '1'))
         assert(not pcall(rift.env.set, '', '1'))",
    );
}

#[test]
fn sys_info_and_now() {
    let host = host();
    run(
        &host,
        "local info = rift.sys.info()
         assert(type(info.os) == 'string' and #info.os > 0)
         assert(type(info.arch) == 'string' and #info.arch > 0)
         assert(type(info.hostname) == 'string')
         local a = rift.sys.now()
         local b = rift.sys.now()
         assert(math.type(a) == 'integer' and b >= a)",
    );
}
