use super::common::*;
use super::*;

fn write_plugin(dir: &std::path::Path, file: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(dir).expect("mkdir failed");
    let path = dir.join(file);
    std::fs::write(&path, "rift.notify('info', 'loaded')").expect("write failed");
    path
}

#[test]
fn same_identity_from_two_files_fails_the_second_and_names_both_paths() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let first = write_plugin(&dir.path().join("a"), "shared.lua");
    let second = write_plugin(&dir.path().join("b"), "shared.lua");
    let mut editor = create_editor();

    assert!(editor.plugin_host.lua_load_file(&first).is_none());
    let err = editor
        .plugin_host
        .lua_load_file(&second)
        .expect("duplicate identity must fail");
    assert!(err.contains(&first.display().to_string()), "{err}");
    assert!(err.contains(&second.display().to_string()), "{err}");
}

#[test]
fn user_is_a_reserved_plugin_name() {
    let dir = tempfile::tempdir().expect("tempdir failed");
    let path = write_plugin(dir.path(), "user.lua");
    let mut editor = create_editor();

    let err = editor
        .plugin_host
        .lua_load_file(&path)
        .expect("reserved name must fail");
    assert!(err.contains("reserved"), "{err}");
}
