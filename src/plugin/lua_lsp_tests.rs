use super::*;
use serde_json::json;

fn client(id: u64, language: &str, encoding: &'static str, buffers: &[u64]) -> LspClientInfo {
    LspClientInfo {
        id,
        name: format!("{language}-server"),
        language: language.to_owned(),
        root: Some(format!("/work/{language}")),
        capabilities: vec!["definition", "hover"],
        state: "running",
        encoding,
        buffers: buffers.to_vec(),
    }
}

fn host_with(clients: Vec<LspClientInfo>, lines: &[&str]) -> LuaHost {
    let host = LuaHost::new().expect("LuaHost::new failed");
    let mut buffer = crate::buffer::TextBuffer::default();
    crate::document::ops::Edit::type_text(lines.join("\n")).apply_to(&mut buffer);
    host.update_state(StateUpdate {
        buf_id: 1,
        bufs: Some(vec![
            (
                1,
                BufUpdate {
                    text: Some(buffer),
                    ..Default::default()
                },
            ),
            (2, BufUpdate::default()),
        ]),
        mode: "normal",
        lsp_clients: Some(clients),
        ..Default::default()
    });
    host
}

fn eval<T: FromLua>(host: &LuaHost, code: &str) -> T {
    host.lua.load(code).eval().expect("lua eval failed")
}

fn raises(host: &LuaHost, code: &str) -> String {
    host.exec(code).expect("call should raise")
}

fn two_clients() -> Vec<LspClientInfo> {
    vec![
        client(1, "rust", "utf-16", &[1]),
        client(2, "python", "utf-8", &[2]),
    ]
}

#[test]
fn clients_reports_identity_and_filters_by_language_and_buffer() {
    let host = host_with(two_clients(), &["a"]);
    let shape: String = eval(
        &host,
        r#"
        local c = rift.lsp.clients()
        local caps = table.concat(c[1].capabilities, ",")
        return table.concat({ #c, c[1].id, c[1].name, c[1].language, c[1].root,
            caps, c[1].state, c[1].encoding, c[2].encoding }, "|")
        "#,
    );
    assert_eq!(
        shape,
        "2|1|rust-server|rust|/work/rust|definition,hover|running|utf-16|utf-8"
    );
    let filtered: String = eval(
        &host,
        r#"
        local by_language = rift.lsp.clients({ language = "python" })
        local by_buf = rift.lsp.clients({ buf = rift.buf(1) })
        local none = rift.lsp.clients({ language = "go" })
        return table.concat({ #by_language, by_language[1].id, #by_buf, by_buf[1].id, #none }, "|")
        "#,
    );
    assert_eq!(filtered, "1|2|1|1|0");
    assert!(raises(&host, "rift.lsp.clients({ buf = 99 })").contains("no open buffer 99"));
}

#[test]
fn to_lsp_counts_utf16_units_and_utf8_bytes_per_client_encoding() {
    let host = host_with(two_clients(), &["abc", "é🦀x"]);
    let units: String = eval(
        &host,
        r#"
        local b = rift.buf(1)
        local function at(col, client) return b:to_lsp({ row = 2, col = col }, client).character end
        local ascii = b:to_lsp({ row = 1, col = 2 }, 1)
        return table.concat({ ascii.line, ascii.character, at(0, 1), at(2, 1), at(6, 1), at(7, 1),
            at(2, 2), at(6, 2), at(7, 2), b:to_lsp({ row = 2, col = 6 }, rift.lsp.clients()[1]).line }, "|")
        "#,
    );
    assert_eq!(units, "0|2|0|1|3|4|2|6|7|1");
}

#[test]
fn from_lsp_maps_units_back_to_bytes_and_clamps_past_the_line_end() {
    let host = host_with(two_clients(), &["abc", "é🦀x"]);
    let bytes: String = eval(
        &host,
        r#"
        local b = rift.buf(1)
        local function at(character, client)
            local p = b:from_lsp({ line = 1, character = character }, client)
            return p.row .. ":" .. p.col
        end
        local ascii = b:from_lsp({ line = 0, character = 2 }, 1)
        return table.concat({ ascii.row .. ":" .. ascii.col, at(0, 1), at(1, 1), at(3, 1), at(4, 1),
            at(99, 1), at(2, 2), at(6, 2), at(99, 2) }, "|")
        "#,
    );
    assert_eq!(bytes, "1:2|2:0|2:2|2:6|2:7|2:7|2:2|2:6|2:7");
}

#[test]
fn lsp_position_conversions_raise_on_bad_clients_and_positions() {
    let host = host_with(two_clients(), &["abc", "é🦀x"]);
    for (code, message) in [
        (
            "rift.buf(1):to_lsp({ row = 1, col = 0 }, 99)",
            "unknown lsp client 99",
        ),
        (
            "rift.buf(1):from_lsp({ line = 0, character = 0 }, { id = 99 })",
            "unknown lsp client 99",
        ),
        (
            "rift.buf(1):to_lsp({ row = 1, col = 0 }, 'rust')",
            "expected lsp client id or table",
        ),
        (
            "rift.buf(1):to_lsp({ row = 2, col = 1 }, 1)",
            "position out of range",
        ),
        (
            "rift.buf(1):to_lsp({ row = 3, col = 0 }, 1)",
            "position out of range",
        ),
        (
            "rift.buf(1):from_lsp({ line = 2, character = 0 }, 1)",
            "position out of range",
        ),
        (
            "rift.buf(1):from_lsp({ row = 1, col = 0 }, 1)",
            "position needs line and character",
        ),
    ] {
        let error = raises(&host, code);
        assert!(error.contains(message), "{code}: {error}");
    }
}

const RECORD: &str =
    "function(err, res) _G.calls = (_G.calls or 0) + 1 _G.err = err _G.res = res end";

fn requested(host: &LuaHost) -> (u64, PluginMutation) {
    let mut mutations = host.drain_mutations();
    assert_eq!(mutations.len(), 1, "{mutations:?}");
    let mutation = mutations.remove(0);
    match &mutation {
        PluginMutation::LspRequest { token, .. } => (*token, mutation),
        other => panic!("expected LspRequest, got {other:?}"),
    }
}

#[test]
fn request_queues_json_params_and_delivers_the_result_once() {
    let host = host_with(two_clients(), &["a"]);
    let shape: String = eval(
        &host,
        &format!(
            r#"
            local ok, id = rift.lsp.request("custom/echo", {{ a = 1, list = {{ 1, 2 }} }},
                {RECORD}, {{ timeout_ms = 500 }})
            _G.rid = id
            return tostring(ok) .. "|" .. math.type(id)
            "#
        ),
    );
    assert_eq!(shape, "true|integer");
    let (token, mutation) = requested(&host);
    match mutation {
        PluginMutation::LspRequest {
            client,
            method,
            params,
            timeout_ms,
            ..
        } => {
            assert_eq!(client, 1);
            assert_eq!(method, "custom/echo");
            assert_eq!(params, json!({ "a": 1, "list": [1, 2] }));
            assert_eq!(timeout_ms, Some(500));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(eval::<u64>(&host, "return _G.rid"), token);

    host.deliver_lsp_response(token, Ok(json!({ "x": [10, 20], "s": "t", "gone": null })));
    host.deliver_lsp_response(token, Ok(json!({})));
    let seen: String = eval(
        &host,
        "return table.concat({ _G.calls, tostring(_G.err), _G.res.x[2], _G.res.s, tostring(_G.res.gone) }, '|')",
    );
    assert_eq!(seen, "1|nil|20|t|nil");
}

#[test]
fn request_error_reaches_the_callback_as_its_first_argument() {
    let host = host_with(two_clients(), &["a"]);
    host.exec(&format!(
        r#"rift.lsp.request("custom/fail", {{}}, {RECORD}, {{ client = 2 }})"#
    ))
    .is_none()
    .then_some(())
    .expect("request should queue");
    let (token, mutation) = requested(&host);
    assert!(matches!(
        mutation,
        PluginMutation::LspRequest { client: 2, .. }
    ));

    host.deliver_lsp_response(token, Err("boom".to_owned()));
    let seen: String = eval(&host, "return _G.err .. '|' .. tostring(_G.res)");
    assert_eq!(seen, "boom|nil");
}

#[test]
fn request_without_a_serving_client_returns_nil_and_a_message() {
    let host = host_with(vec![client(1, "rust", "utf-16", &[1])], &["a"]);
    let result: String = eval(
        &host,
        &format!(
            r#"
            local ok, err = rift.lsp.request("m", {{}}, {RECORD}, {{ buf = 2 }})
            local ok2, err2 = rift.lsp.notify("m", {{}}, {{ buf = 2 }})
            return tostring(ok) .. "|" .. err .. "|" .. tostring(ok2) .. "|" .. err2
            "#
        ),
    );
    assert_eq!(
        result,
        "nil|no lsp client for buffer 2|nil|no lsp client for buffer 2"
    );
    assert!(host.drain_mutations().is_empty());
}

#[test]
fn request_and_notify_raise_on_misuse() {
    let host = host_with(two_clients(), &["a"]);
    for (code, message) in [
        (
            format!(r#"rift.lsp.request("m", {{}}, {RECORD}, {{ client = 99 }})"#),
            "unknown lsp client 99",
        ),
        (
            r#"rift.lsp.notify("m", {}, { client = 99 })"#.to_owned(),
            "unknown lsp client 99",
        ),
        (
            format!(r#"rift.lsp.request("m", {{}}, {RECORD}, {{ timeout_ms = 0 }})"#),
            "timeout_ms must be positive",
        ),
        (
            format!(r#"rift.lsp.request("m", {{}}, {RECORD}, {{ buf = 77 }})"#),
            "no open buffer 77",
        ),
        (
            format!(r#"rift.lsp.request("m", {{ f = print }}, {RECORD})"#),
            "rift.lsp.request: params",
        ),
        (
            r#"rift.lsp.request("m", {}, "not a function")"#.to_owned(),
            "function",
        ),
        (r#"rift.lsp.on("m", 5)"#.to_owned(), "function"),
    ] {
        let error = raises(&host, &code);
        assert!(error.contains(message), "{code}: {error}");
    }
    assert!(host.drain_mutations().is_empty());
}

#[test]
fn cancel_forgets_the_callback_and_queues_a_cancel_once() {
    let host = host_with(two_clients(), &["a"]);
    let _ = host.exec(&format!(
        r#"_, _G.rid = rift.lsp.request("m", {{}}, {RECORD})"#
    ));
    let (token, _) = requested(&host);

    let _ = host.exec("rift.lsp.cancel(_G.rid)");
    let _ = host.exec("rift.lsp.cancel(_G.rid)");
    let _ = host.exec("rift.lsp.cancel(123456)");
    let mutations = host.drain_mutations();
    assert!(
        matches!(mutations.as_slice(), [PluginMutation::LspCancel { token: t }] if *t == token),
        "{mutations:?}"
    );
    host.deliver_lsp_response(token, Ok(json!(1)));
    assert!(eval::<LuaValue>(&host, "return _G.calls").is_nil());
}

#[test]
fn notify_queues_and_on_handlers_get_params_and_client() {
    let host = host_with(two_clients(), &["a"]);
    let _ = host.exec(
        r#"
        rift.lsp.notify("custom/n", { a = true }, { client = rift.lsp.clients()[2] })
        rift.lsp.on("custom/ev", function(params, client)
            _G.seen = params.k .. ":" .. client.language .. ":" .. client.encoding
        end)
        "#,
    );
    let mutations = host.drain_mutations();
    assert!(
        matches!(
            &mutations[0],
            PluginMutation::LspNotify { client: 2, method, params }
                if method == "custom/n" && *params == json!({ "a": true })
        ),
        "{mutations:?}"
    );
    assert!(
        matches!(&mutations[1], PluginMutation::LspSubscribe { method } if method == "custom/ev"),
        "{mutations:?}"
    );

    host.deliver_lsp_notification(2, "custom/ev", &json!({ "k": "v" }));
    host.deliver_lsp_notification(2, "custom/unrelated", &json!({ "k": "x" }));
    assert_eq!(eval::<String>(&host, "return _G.seen"), "v:python:utf-8");
}

#[test]
fn unloading_a_plugin_cancels_its_requests_and_drops_its_handlers() {
    let host = host_with(two_clients(), &["a"]);
    let dir = tempfile::tempdir().expect("tempdir failed");
    let write = |file: &str, src: &str| {
        let path = dir.path().join(file);
        std::fs::write(&path, src).unwrap();
        assert!(host.load_file(&path).is_none());
    };
    write(
        "leaving.lua",
        &format!(
            "rift.lsp.request('m', {{}}, {RECORD})\n\
             rift.lsp.on('custom/ev', function() _G.leaving = true end)"
        ),
    );
    let (leaving_token, _) = {
        let mut mutations = host.drain_mutations();
        mutations.retain(|m| matches!(m, PluginMutation::LspRequest { .. }));
        let token = match &mutations[0] {
            PluginMutation::LspRequest { token, .. } => *token,
            other => panic!("{other:?}"),
        };
        (token, mutations)
    };
    write(
        "staying.lua",
        "rift.lsp.on('custom/ev', function() _G.staying = true end)",
    );
    let _ = host.drain_mutations();

    assert!(host.exec("rift.plugins.unload('leaving')").is_none());
    let mutations = host.drain_mutations();
    assert!(
        mutations
            .iter()
            .any(|m| matches!(m, PluginMutation::LspCancel { token } if *token == leaving_token)),
        "{mutations:?}"
    );
    host.deliver_lsp_response(leaving_token, Ok(json!(1)));
    host.deliver_lsp_notification(1, "custom/ev", &json!({}));
    assert!(eval::<LuaValue>(&host, "return _G.calls").is_nil());
    assert!(eval::<LuaValue>(&host, "return _G.leaving").is_nil());
    assert!(eval::<bool>(&host, "return _G.staying"));
}
