use super::*;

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
