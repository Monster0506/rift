use super::*;

fn host() -> LuaHost {
    let host = LuaHost::new().expect("LuaHost::new failed");
    host.update_state(StateUpdate {
        buf_id: 1,
        bufs: Some(vec![(1, BufUpdate::default()), (2, BufUpdate::default())]),
        mode: "normal",
        ..Default::default()
    });
    host
}

fn load(host: &LuaHost, file: &str, src: &str) -> Option<String> {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let path = dir.path().join(file);
    std::fs::write(&path, src).expect("write failed");
    host.load_file(&path)
}

fn run(host: &LuaHost, code: &str) {
    let result = host.exec(code);
    assert!(result.is_none(), "lua failed: {result:?}");
}

fn notes(host: &LuaHost) -> Vec<String> {
    host.drain_mutations()
        .into_iter()
        .filter_map(|m| match m {
            PluginMutation::Notify { message, .. } => Some(message),
            _ => None,
        })
        .collect()
}

#[test]
fn defined_option_validates_resets_and_reports_changes() {
    let host = host();
    let err = load(
        &host,
        "fmt.lua",
        r#"
        rift.opt.define{ name = "fmt.width", type = "integer", default = 80, desc = "Wrap width" }
        rift.opt.define{ name = "fmt.mode", type = "enum", choices = { "fast", "slow" }, default = "fast", desc = "Mode" }
        rift.opt.on_change("fmt.width", function(ev)
            rift.notify("info", "changed " .. ev.name .. "=" .. rift.opt.get("fmt.width"))
        end)
        "#,
    );
    assert!(err.is_none(), "{err:?}");
    run(
        &host,
        r#"
        assert(rift.opt.get("fmt.width") == 80)
        rift.opt.set("fmt.width", 100)
        assert(rift.opt.get("fmt.width") == 100)
        local ok, e = pcall(rift.opt.set, "fmt.width", "wide")
        assert(not ok and tostring(e):find("expects integer"), tostring(e))
        ok, e = pcall(rift.opt.set, "fmt.mode", "medium")
        assert(not ok and tostring(e):find("must be one of"), tostring(e))
        ok, e = pcall(rift.opt.set, "fmt.width", nil)
        assert(not ok and tostring(e):find("rift.opt.reset"), tostring(e))
        rift.opt.reset("fmt.width")
        assert(rift.opt.get("fmt.width") == 80)
        rift.opt.set("fmt.mode", "slow")
        assert(rift.opt.get("fmt.mode") == "slow")
        "#,
    );
    assert_eq!(
        notes(&host),
        ["changed fmt.width=100", "changed fmt.width=80"]
    );
}

#[test]
fn table_options_are_copied_in_and_out() {
    let host = host();
    let err = load(
        &host,
        "tbl.lua",
        r#"rift.opt.define{ name = "tbl.pairs", type = "table", default = { a = 1 }, desc = "Pairs" }"#,
    );
    assert!(err.is_none(), "{err:?}");
    run(
        &host,
        r#"
        local got = rift.opt.get("tbl.pairs")
        got.a = 99
        assert(rift.opt.get("tbl.pairs").a == 1, "get must return a copy")
        local mine = { b = 2 }
        rift.opt.set("tbl.pairs", mine)
        mine.b = 3
        assert(rift.opt.get("tbl.pairs").b == 2, "set must store a copy")
        rift.opt.reset("tbl.pairs")
        assert(rift.opt.get("tbl.pairs").a == 1 and rift.opt.get("tbl.pairs").b == nil)
        "#,
    );
}

#[test]
fn buffer_scoped_option_keeps_a_value_per_buffer() {
    let host = host();
    let err = load(
        &host,
        "scoped.lua",
        r#"rift.opt.define{ name = "scoped.indent", type = "integer", default = 2, scope = "buf", desc = "Indent" }"#,
    );
    assert!(err.is_none(), "{err:?}");
    run(
        &host,
        r#"
        rift.opt.set("scoped.indent", 4, { buf = 2 })
        assert(rift.opt.get("scoped.indent", { buf = 2 }) == 4)
        assert(rift.opt.get("scoped.indent", { buf = 1 }) == 2)
        assert(rift.opt.get("scoped.indent", { scope = "global" }) == 2)
        rift.opt.reset("scoped.indent", { buf = 2 })
        assert(rift.opt.get("scoped.indent", { buf = 2 }) == 2)
        "#,
    );
}

#[test]
fn define_rejects_misuse() {
    let host = host();
    let err = load(
        &host,
        "owner.lua",
        r#"rift.opt.define{ name = "other.width", type = "integer", default = 1, desc = "x" }"#,
    )
    .expect("foreign prefix must fail");
    assert!(err.contains("must start with \"owner.\""), "{err}");
    for (file, body, needle) in [
        (
            "editor.lua",
            r#"{ name = "editor.poll_rate", type = "integer", default = 1 }"#,
            "built-in option",
        ),
        (
            "badtype.lua",
            r#"{ name = "badtype.x", type = "float", default = 1 }"#,
            "unknown option type",
        ),
        (
            "baddef.lua",
            r#"{ name = "baddef.x", type = "integer", default = "no" }"#,
            "expects integer",
        ),
        (
            "nodef.lua",
            r#"{ name = "nodef.x", type = "integer" }"#,
            "needs a default",
        ),
        (
            "win.lua",
            r#"{ name = "win.x", type = "integer", default = 1, scope = "win" }"#,
            "not supported yet",
        ),
        (
            "enum.lua",
            r#"{ name = "enum.x", type = "enum", default = "a" }"#,
            "needs choices",
        ),
        (
            "deep.lua",
            r#"{ name = "deep.x", type = "integer", default = 1, merge = "deep" }"#,
            "cannot merge deeply",
        ),
        (
            "extra.lua",
            r#"{ name = "extra.x", type = "integer", default = 1, colour = 1 }"#,
            "unknown option field",
        ),
    ] {
        let err = load(&host, file, &format!("rift.opt.define{body}"))
            .unwrap_or_else(|| panic!("{file} must fail"));
        assert!(err.contains(needle), "{file}: {err}");
    }
}

#[test]
fn defining_another_plugins_option_raises() {
    let host = host();
    let first = load(
        &host,
        "a.lua",
        r#"rift.opt.define{ name = "a.b.size", type = "integer", default = 1, desc = "x" }"#,
    );
    assert!(first.is_none(), "{first:?}");
    let err = load(
        &host,
        "a.b.lua",
        r#"rift.opt.define{ name = "a.b.size", type = "integer", default = 2, desc = "x" }"#,
    )
    .expect("second owner must fail");
    assert!(err.contains("already defined by a"), "{err}");
}

#[test]
fn option_list_covers_plugin_and_built_in_options() {
    let host = host();
    let err = load(
        &host,
        "lister.lua",
        r#"
        rift.opt.define{ name = "lister.mode", type = "enum", choices = { "a", "b" }, default = "a", desc = "Mode" }
        rift.opt.define{ name = "lister.size", type = "integer", default = 7, desc = "Size" }
        "#,
    );
    assert!(err.is_none(), "{err:?}");
    run(
        &host,
        r#"
        local rows = rift.opt.list{ prefix = "lister." }
        assert(#rows == 2)
        assert(rows[1].name == "lister.mode" and rows[1].type == "enum" and rows[1].choices[2] == "b")
        assert(rows[2].name == "lister.size" and rows[2].default == 7 and rows[2].desc == "Size")
        assert(rows[2].scope == "global" and rows[2].owner == "lister")
        local tab = rift.opt.list{ prefix = "tabwidth" }[1]
        assert(tab.type == "integer" and tab.scope == "buf" and type(tab.default) == "number" and tab.desc ~= "")
        assert(#rift.opt.list{ owner = "lister" } == 2)
        assert(#rift.opt.list{ scope = "buf" } >= 2)
        local ok, e = pcall(rift.opt.list, { colour = "x" })
        assert(not ok and tostring(e):find("unknown option list field"))
        "#,
    );
}

#[test]
fn built_in_options_reset_to_their_default() {
    let host = host();
    run(
        &host,
        r#"
        local default = rift.opt.list{ prefix = "tabwidth" }[1].default
        rift.opt.set("tabwidth", default + 3)
        assert(rift.opt.get("tabwidth") == default + 3)
        rift.opt.reset("tabwidth")
        assert(rift.opt.get("tabwidth") == default)
        local ok, e = pcall(rift.opt.reset, "no.such.option")
        assert(not ok and tostring(e):find("unknown option"), tostring(e))
        ok, e = pcall(rift.opt.on_change, "no.such.option", function() end)
        assert(not ok and tostring(e):find("unknown option"), tostring(e))
        "#,
    );
}
