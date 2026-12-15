use super::*;
use crate::character::Character;
use crate::job_manager::{CancellationSignal, Job, JobMessage};

fn make_signal() -> CancellationSignal {
    CancellationSignal::new(false)
}

fn run_load_job(path: PathBuf) -> FileLoadResult {
    let (tx, rx) = crossbeam_channel::unbounded();
    let doc_id: crate::document::DocumentId = crate::document::DocumentId::new(42);
    let job = Box::new(FileLoadJob::new(doc_id, path, FileLoadMode::Open));
    job.run(1, tx, make_signal());

    *crate::job_manager::jobs::test_support::recv_custom_payload::<FileLoadResult>(&rx)
        .expect("FileLoadJob did not produce a FileLoadResult")
}

#[test]
fn file_load_job_strips_utf8_bom() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bom.txt");
    std::fs::write(&path, b"\xEF\xBB\xBFhello").unwrap();

    let result = run_load_job(path);
    let chars: Vec<Character> = result.line_index.table.iter().collect();

    assert_eq!(chars.len(), 5);
    assert_eq!(chars[0], Character::Unicode('h'));
}

fn run_save_job(path: PathBuf, content: &str, overwrite: bool) -> bool {
    let (tx, rx) = crossbeam_channel::unbounded();
    let chars: Vec<Character> = content.chars().map(Character::Unicode).collect();
    let piece_table = crate::buffer::rope::PieceTable::new(chars);
    let job = Box::new(FileSaveJob::new(
        crate::document::DocumentId::new(1),
        piece_table,
        path,
        crate::document::LineEnding::LF,
        false,
        0,
        overwrite,
    ));
    job.run(1, tx, make_signal());
    rx.into_iter()
        .any(|m| matches!(m, JobMessage::Finished(_, true)))
}

#[test]
fn file_save_job_uses_tilde_suffix_for_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hello.txt");

    let succeeded = run_save_job(path.clone(), "hello", true);
    assert!(succeeded);

    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello");

    let old_tmp = dir.path().join(".hello.txt.tmp");
    assert!(
        !old_tmp.exists(),
        "old-style temp file should not exist: {old_tmp:?}"
    );

    let tilde_tmp = dir.path().join("hello.txt~");
    assert!(
        !tilde_tmp.exists(),
        "tilde temp file should be renamed away: {tilde_tmp:?}"
    );
}

#[test]
fn file_save_job_does_not_replace_a_new_destination_without_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("created-before-write.txt");
    std::fs::write(&path, "other save").unwrap();

    assert!(!run_save_job(path.clone(), "new data", false));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "other save");
}

#[test]
fn file_load_job_decodes_multibyte_utf8() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("em_dash.txt");
    std::fs::write(&path, "a—b").unwrap();

    let result = run_load_job(path);
    let chars: Vec<Character> = result.line_index.table.iter().collect();

    assert_eq!(chars.len(), 3);
    assert_eq!(chars[0], Character::Unicode('a'));
    assert_eq!(chars[1], Character::Unicode('—'));
    assert_eq!(chars[2], Character::Unicode('b'));
}

#[test]
fn file_load_then_save_job_preserves_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rt.txt");
    let bytes = b"\xEF\xBB\xBFa\r\nb\nc\rd";
    std::fs::write(&path, bytes).unwrap();

    let loaded = run_load_job(path.clone());
    let (tx, rx) = crossbeam_channel::unbounded();
    let job = Box::new(FileSaveJob::new(
        crate::document::DocumentId::new(1),
        loaded.line_index.table,
        path.clone(),
        loaded.line_ending,
        loaded.has_bom,
        0,
        true,
    ));
    job.run(1, tx, make_signal());
    assert!(rx
        .into_iter()
        .any(|m| matches!(m, JobMessage::Finished(_, true))));

    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}
