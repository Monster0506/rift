use super::LuaHost;

fn run(code: &str) {
    let host = LuaHost::new().expect("LuaHost::new failed");
    let check = host.exec(code);
    assert!(check.is_none(), "{check:?}");
}

#[test]
fn test_json_encode_arrays_objects_and_escapes() {
    run(r#"
        assert(rift.json.encode({1, 2, "a"}) == '[1,2,"a"]')
        assert(rift.json.encode({b = 1, a = true}) == '{"a":true,"b":1}')
        assert(rift.json.encode({}) == '{}')
        assert(rift.json.encode(nil) == 'null')
        assert(rift.json.encode("q\"\\\n\t\1é") == '"q\\"\\\\\\n\\t\\u0001é"')
        assert(rift.json.encode({x = {1, {y = 2}}}) == '{"x":[1,{"y":2}]}')
    "#);
}

#[test]
fn test_json_encode_rejects_nan_inf_cycles_and_depth() {
    run(r#"
        assert(not pcall(rift.json.encode, 0/0))
        assert(not pcall(rift.json.encode, math.huge))
        local t = {}; t.self = t
        assert(not pcall(rift.json.encode, t))
        local deep = {}
        local cur = deep
        for _ = 1, 300 do cur.n = {}; cur = cur.n end
        assert(not pcall(rift.json.encode, deep))
    "#);
}

#[test]
fn test_json_decode_values_and_errors() {
    run(r#"
        local v = rift.json.decode('{"a":[1,2.5,"x\\u00e9\\n"],"b":null,"c":false}')
        assert(v.a[1] == 1 and math.type(v.a[1]) == "integer")
        assert(v.a[2] == 2.5 and v.a[3] == "xé\n")
        assert(v.b == nil and v.c == false)
        assert(rift.json.decode("1e3") == 1000.0)
        local nilv, err = rift.json.decode("{bad")
        assert(nilv == nil and type(err) == "string")
        local n2, e2 = rift.json.decode("[1] x")
        assert(n2 == nil and e2 ~= nil)
        assert(rift.json.decode("null") == nil)
    "#);
}

#[test]
fn test_json_decode_depth_limit_is_200() {
    run(r#"
        local ok200 = rift.json.decode(string.rep("[", 200) .. string.rep("]", 200))
        assert(type(ok200) == "table")
        local v, err = rift.json.decode(string.rep("[", 201) .. string.rep("]", 201))
        assert(v == nil and err:find("deeply"))
        local s = rift.json.decode('["' .. string.rep("[", 500) .. '"]')
        assert(s[1] == string.rep("[", 500))
    "#);
}

#[test]
fn test_inspect_sorted_cycle_and_depth() {
    run(r#"
        assert(rift.inspect({b = 1, a = "s", 10, 20}) == '{10, 20, a = "s", b = 1}')
        assert(rift.inspect(nil) == "nil" and rift.inspect(true) == "true")
        local t = {}; t.me = t
        assert(rift.inspect(t) == "{me = <cycle>}")
        local deep = {{{{{{{}}}}}}}
        assert(rift.inspect(deep) == "{{{{{{...}}}}}}")
        assert(rift.inspect({[5] = "x", [2] = "y"}) == '{[2] = "y", [5] = "x"}')
    "#);
}
