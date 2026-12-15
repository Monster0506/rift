use super::Editor;
use crate::test_utils::MockTerminal;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

pub(super) fn create_editor() -> Editor<MockTerminal> {
    let term = MockTerminal::new(24, 80);
    Editor::new(term).unwrap()
}

pub(super) fn drain_jobs(editor: &mut Editor<MockTerminal>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match editor
            .job_manager
            .receiver()
            .recv_timeout(Duration::from_millis(50))
        {
            Ok(msg) => {
                editor.handle_job_message(msg);
            }
            Err(_) => {
                if !editor.job_manager.any_job_thread_alive() {
                    break;
                }
            }
        }
        if Instant::now() >= deadline {
            break;
        }
    }
}

fn init_repo_with_commit(dir: &std::path::Path) {
    crate::git::run_checked(dir, &["init", "--quiet"]).unwrap();
    crate::git::run_checked(dir, &["config", "user.email", "t@example.com"]).unwrap();
    crate::git::run_checked(dir, &["config", "user.name", "T"]).unwrap();
    std::fs::write(dir.join("tracked.txt"), "line one\nline two\n").unwrap();
    crate::git::run_checked(dir, &["add", "tracked.txt"]).unwrap();
    crate::git::run_checked(dir, &["commit", "-m", "init", "--quiet"]).unwrap();
}

fn open_and_load(editor: &mut Editor<MockTerminal>, path: &std::path::Path) {
    editor
        .open_file(Some(path.display().to_string()), false)
        .unwrap();
    drain_jobs(editor);
}

#[test]
fn open_git_status_populates_sections_from_a_real_repo() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("tracked.txt"), "line one\nline TWO\n").unwrap();
    std::fs::write(dir.path().join("new.txt"), "hello\n").unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));

    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(doc.is_git_status());
    let text = doc.buffer().to_string();
    assert!(text.contains("Unstaged changes"), "{text}");
    assert!(text.contains("tracked.txt"), "{text}");
    assert!(text.contains("Untracked files"), "{text}");
    assert!(text.contains("new.txt"), "{text}");
}

#[test]
fn cursor_stage_action_runs_git_add_and_refreshes_the_buffer() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("new.txt"), "hello\n").unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);

    let doc_id = editor.active_document_id();
    {
        let doc = editor.document_manager.get_document_mut(doc_id).unwrap();
        let target_line = (0..doc.buffer().get_total_lines())
            .find(|&l| {
                doc.annotations
                    .git_status_entry_at_line(l)
                    .is_some_and(|(p, ..)| p == "new.txt")
            })
            .expect("must find new.txt line");
        let start = doc.buffer().line_index.get_start(target_line).unwrap();
        let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
    }
    editor.git_status_cursor_action("stage");
    drain_jobs(&mut editor);

    let status = crate::git::run_checked(dir.path(), &["status", "--porcelain=v2"]).unwrap();
    assert!(
        status.contains("1 A. N...") && status.contains("new.txt"),
        "expected new.txt staged as added: {status}"
    );
    assert!(status.contains("new.txt"), "{status}");
}

fn cursor_to_entry<T: crate::term::TerminalBackend>(editor: &mut Editor<T>, path: &str) {
    let doc = editor
        .document_manager
        .get_document_mut(editor.active_document_id())
        .unwrap();
    let line = (0..doc.buffer().get_total_lines())
        .find(|&l| {
            doc.annotations
                .git_status_entry_at_line(l)
                .is_some_and(|(p, ..)| p == path)
        })
        .expect("status entry line");
    let start = doc.buffer().line_index.get_start(line).unwrap();
    let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
}

fn porcelain(dir: &std::path::Path) -> String {
    crate::git::run_checked(dir, &["status", "--porcelain"]).unwrap()
}

#[test]
fn unstage_rename_line_unstages_both_paths() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    crate::git::run_checked(dir.path(), &["mv", "tracked.txt", "renamed.txt"]).unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("renamed.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);
    cursor_to_entry(&mut editor, "renamed.txt");
    editor.git_status_cursor_action("unstage");
    drain_jobs(&mut editor);

    let status = porcelain(dir.path());
    assert!(status.contains(" D tracked.txt"), "{status}");
    assert!(status.contains("?? renamed.txt"), "{status}");
}

#[test]
fn unstage_in_repo_without_commits_unstages_file() {
    let dir = tempfile::tempdir().unwrap();
    crate::git::run_checked(dir.path(), &["init", "--quiet"]).unwrap();
    std::fs::write(dir.path().join("new.txt"), "hello\n").unwrap();
    crate::git::run_checked(dir.path(), &["add", "new.txt"]).unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("new.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);
    cursor_to_entry(&mut editor, "new.txt");
    editor.git_status_cursor_action("unstage");
    drain_jobs(&mut editor);

    assert_eq!(porcelain(dir.path()).trim_end(), "?? new.txt");
}

#[test]
fn fast_double_toggle_in_status_unstages_file() {
    use crate::replay::backend::ReplayBackend;

    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("tracked.txt"), "line one\nline TWO\n").unwrap();

    let backend = ReplayBackend::new(Vec::new(), 24, 80);
    let path = dir.path().join("tracked.txt").display().to_string();
    let mut editor = Editor::with_file(backend, Some(&path)).unwrap();
    drain_jobs_replay(&mut editor);
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs_replay(&mut editor);
    cursor_to_entry(&mut editor, "tracked.txt");

    let keys = crate::key::notation::parse_key_sequence("--").unwrap();
    editor.term.push_keys(keys.clone());
    for _ in &keys {
        editor.tick().unwrap();
    }
    drain_jobs_replay(&mut editor);
    editor.tick().unwrap();
    drain_jobs_replay(&mut editor);

    let staged = crate::git::run_checked(dir.path(), &["diff", "--cached", "--name-only"]).unwrap();
    assert_eq!(staged, "", "second '-' must unstage");
    assert!(porcelain(dir.path()).contains(" M tracked.txt"));
}

#[test]
fn git_status_buffer_is_read_only_and_wq_reports_cannot_be_saved() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(doc.is_read_only(), "GitStatus must be read-only");

    let before = doc.buffer().to_string();
    assert!(!editor.execute_buffer_command(crate::command::Command::DeleteRows(1)));
    let after = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap()
        .buffer()
        .to_string();
    assert_eq!(
        before, after,
        "dd must not mutate a read-only status buffer"
    );

    editor.save_buffer(editor.active_document_id(), None, false);
    assert!(
        editor
            .state
            .notifications
            .iter_active()
            .any(|n| n.message.contains("cannot be saved")),
        "wq on the status buffer must report it cannot be saved, not silently reconcile edits"
    );
}

#[test]
fn wq_on_a_git_commit_message_buffer_commits_and_quits_instead_of_erroring() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("tracked.txt"), "line one\nline TWO\n").unwrap();
    crate::git::run_checked(dir.path(), &["add", "tracked.txt"]).unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git_commit_new();
    let commit_doc_id = editor.active_document_id();
    {
        let doc = editor
            .document_manager
            .get_document_mut(commit_doc_id)
            .unwrap();
        doc.replace_content(
            "wq commits this buffer",
            crate::document::ops::ContentKind::Render,
        );
    }

    editor.handle_action(&crate::action::Action::Editor(
        crate::action::EditorAction::SaveAndQuit,
    ));

    let log = crate::git::run_checked(dir.path(), &["log", "-1", "--format=%s"]).unwrap();
    assert_eq!(log.trim(), "wq commits this buffer");
    assert!(
        editor
            .document_manager
            .get_document(commit_doc_id)
            .is_none(),
        "commit buffer should close after :wq"
    );
    assert!(editor.should_quit(), ":wq must still quit the editor");
}

#[test]
fn commit_new_writes_a_real_commit_and_closes_the_buffer() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("tracked.txt"), "line one\nline TWO\n").unwrap();
    crate::git::run_checked(dir.path(), &["add", "tracked.txt"]).unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git_commit_new();

    let commit_doc_id = editor.active_document_id();
    {
        let doc = editor
            .document_manager
            .get_document_mut(commit_doc_id)
            .unwrap();
        doc.replace_content(
            "Update tracked.txt line two",
            crate::document::ops::ContentKind::Render,
        );
    }
    editor.apply_git_commit_message(editor.active_document_id());

    let log = crate::git::run_checked(dir.path(), &["log", "-1", "--format=%s"]).unwrap();
    assert_eq!(log.trim(), "Update tracked.txt line two");
    assert!(
        editor
            .document_manager
            .get_document(commit_doc_id)
            .is_none(),
        "commit message buffer should close after a successful commit"
    );
}

#[test]
fn commit_amend_prefills_head_message_and_amends_in_place() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git_commit_amend();

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert_eq!(doc.buffer().to_string().trim(), "init");

    let commit_doc_id = editor.active_document_id();
    {
        let doc = editor
            .document_manager
            .get_document_mut(commit_doc_id)
            .unwrap();
        doc.replace_content("init (amended)", crate::document::ops::ContentKind::Render);
    }
    editor.apply_git_commit_message(editor.active_document_id());

    let log = crate::git::run_checked(dir.path(), &["log", "--format=%s"]).unwrap();
    let subjects: Vec<&str> = log.lines().collect();
    assert_eq!(
        subjects,
        vec!["init (amended)"],
        "amend must not add a second commit"
    );
}

#[test]
fn commit_fixup_creates_a_fixup_commit_from_staged_changes() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("tracked.txt"), "line one\nline TWO\n").unwrap();
    crate::git::run_checked(dir.path(), &["add", "tracked.txt"]).unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.run_git_commit_fixup();

    let log = crate::git::run_checked(dir.path(), &["log", "--format=%s"]).unwrap();
    let subjects: Vec<&str> = log.lines().collect();
    assert_eq!(
        subjects.len(),
        2,
        "expected init + fixup commit: {subjects:?}"
    );
    assert!(subjects[0].starts_with("fixup! init"), "{subjects:?}");
}

#[test]
fn discard_untracked_entry_deletes_the_file_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    let new_path = dir.path().join("scratch.txt");
    std::fs::write(&new_path, "temp\n").unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);

    let doc_id = editor.active_document_id();
    {
        let doc = editor.document_manager.get_document_mut(doc_id).unwrap();
        let target_line = (0..doc.buffer().get_total_lines())
            .find(|&l| {
                doc.annotations
                    .git_status_entry_at_line(l)
                    .is_some_and(|(p, ..)| p == "scratch.txt")
            })
            .expect("scratch.txt entry line");
        let start = doc.buffer().line_index.get_start(target_line).unwrap();
        let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
    }
    editor.git_status_cursor_action("discard");
    drain_jobs(&mut editor);

    assert!(
        !new_path.exists(),
        "discarding an untracked file must delete it"
    );
}

#[test]
fn expand_and_stage_hunk_leaves_other_hunks_unstaged() {
    let dir = tempfile::tempdir().unwrap();
    crate::git::run_checked(dir.path(), &["init", "--quiet"]).unwrap();
    crate::git::run_checked(dir.path(), &["config", "user.email", "t@example.com"]).unwrap();
    crate::git::run_checked(dir.path(), &["config", "user.name", "T"]).unwrap();
    std::fs::write(
        dir.path().join("multi.txt"),
        "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n",
    )
    .unwrap();
    crate::git::run_checked(dir.path(), &["add", "multi.txt"]).unwrap();
    crate::git::run_checked(dir.path(), &["commit", "-m", "init", "--quiet"]).unwrap();
    std::fs::write(
        dir.path().join("multi.txt"),
        "A\nb\nc\nd\ne\nf\ng\nh\ni\nJ\n",
    )
    .unwrap();

    let diff_out = crate::git::run_checked(dir.path(), &["diff", "--no-ext-diff", "-U1"]).unwrap();
    let files = crate::git::diff::parse_unified_diff(&diff_out);
    assert_eq!(files[0].hunks.len(), 2, "expected two separate hunks");
    let first_hunk = files[0].hunks[0].clone();

    crate::git::apply::stage_hunk(dir.path(), "multi.txt", &first_hunk, false).unwrap();

    let staged =
        crate::git::run_checked(dir.path(), &["diff", "--no-ext-diff", "--cached"]).unwrap();
    assert!(staged.contains("-a"), "{staged}");
    assert!(staged.contains("+A"), "{staged}");
    assert!(
        !staged.contains("-j"),
        "second hunk must stay unstaged: {staged}"
    );

    let worktree = crate::git::run_checked(dir.path(), &["diff", "--no-ext-diff"]).unwrap();
    assert!(worktree.contains("-j"), "{worktree}");
    assert!(worktree.contains("+J"), "{worktree}");
    assert!(
        !worktree.contains("-a"),
        "first hunk must be gone from the worktree diff: {worktree}"
    );
}

#[test]
fn cursor_stage_action_on_a_single_diff_line_stages_only_that_line() {
    let dir = tempfile::tempdir().unwrap();
    crate::git::run_checked(dir.path(), &["init", "--quiet"]).unwrap();
    crate::git::run_checked(dir.path(), &["config", "user.email", "t@example.com"]).unwrap();
    crate::git::run_checked(dir.path(), &["config", "user.name", "T"]).unwrap();
    std::fs::write(dir.path().join("multi.txt"), "a\nb\nc\nd\ne\nf\n").unwrap();
    crate::git::run_checked(dir.path(), &["add", "multi.txt"]).unwrap();
    crate::git::run_checked(dir.path(), &["commit", "-m", "init", "--quiet"]).unwrap();
    std::fs::write(dir.path().join("multi.txt"), "A\nb\nc\nD\ne\nf\n").unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("multi.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);
    {
        let doc = editor
            .document_manager
            .get_document_mut(editor.active_document_id())
            .unwrap();
        let entry_line = (0..doc.buffer().get_total_lines())
            .find(|&l| doc.annotations.git_status_entry_at_line(l).is_some())
            .expect("must find the multi.txt entry line");
        let start = doc.buffer().line_index.get_start(entry_line).unwrap();
        let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
    }
    editor.git_status_toggle_expand();
    drain_jobs(&mut editor);

    let doc_id = editor.active_document_id();
    {
        let doc = editor.document_manager.get_document_mut(doc_id).unwrap();
        let target_line = (0..doc.buffer().get_total_lines())
            .find(|&l| {
                doc.annotations
                    .git_hunk_line_at_line(l)
                    .is_some_and(|(_, _, _, line_index)| line_index == 1)
            })
            .expect("must find the '+A' hunk line");
        let start = doc.buffer().line_index.get_start(target_line).unwrap();
        let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
    }
    editor.git_status_cursor_action("stage");
    drain_jobs(&mut editor);

    let staged =
        crate::git::run_checked(dir.path(), &["diff", "--no-ext-diff", "--cached"]).unwrap();
    assert!(
        staged.contains("-a") && staged.contains("+A"),
        "expected 'a'->'A' staged: {staged}"
    );
    assert!(
        !staged.contains("-d") && !staged.contains("+D"),
        "'d'->'D' must stay unstaged: {staged}"
    );

    let worktree = crate::git::run_checked(dir.path(), &["diff", "--no-ext-diff"]).unwrap();
    assert!(
        worktree.contains("-d") && worktree.contains("+D"),
        "expected 'd'->'D' still in the worktree diff: {worktree}"
    );
    assert!(
        !worktree.contains("-a") && !worktree.contains("+A"),
        "'a'->'A' must be gone from the worktree diff: {worktree}"
    );
}

#[test]
fn expanding_an_untracked_files_entry_shows_its_hunk_diff() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("new.txt"), "one\ntwo\nthree\n").unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);

    let doc_id = editor.active_document_id();
    {
        let doc = editor.document_manager.get_document_mut(doc_id).unwrap();
        let entry_line = (0..doc.buffer().get_total_lines())
            .find(|&l| {
                doc.annotations
                    .git_status_entry_at_line(l)
                    .is_some_and(|(path, section, _)| path == "new.txt" && section == "untracked")
            })
            .expect("must find the untracked new.txt entry line");
        let start = doc.buffer().line_index.get_start(entry_line).unwrap();
        let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
    }
    editor.git_status_toggle_expand();
    drain_jobs(&mut editor);

    let doc = editor.document_manager.get_document(doc_id).unwrap();
    let text = doc.buffer().to_string();
    assert!(
        text.contains("+one"),
        "expected new.txt's content as additions: {text}"
    );
    assert!(text.contains("+two"), "{text}");
    assert!(text.contains("+three"), "{text}");
}

#[test]
fn cursor_stage_action_on_an_untracked_files_hunk_line_stages_only_that_line() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("new.txt"), "one\ntwo\nthree\n").unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);

    let doc_id = editor.active_document_id();
    {
        let doc = editor.document_manager.get_document_mut(doc_id).unwrap();
        let entry_line = (0..doc.buffer().get_total_lines())
            .find(|&l| {
                doc.annotations
                    .git_status_entry_at_line(l)
                    .is_some_and(|(path, section, _)| path == "new.txt" && section == "untracked")
            })
            .expect("must find the untracked new.txt entry line");
        let start = doc.buffer().line_index.get_start(entry_line).unwrap();
        let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
    }
    editor.git_status_toggle_expand();
    drain_jobs(&mut editor);

    {
        let doc = editor.document_manager.get_document_mut(doc_id).unwrap();
        let target_line = (0..doc.buffer().get_total_lines())
            .find(|&l| {
                doc.annotations
                    .git_hunk_line_at_line(l)
                    .is_some_and(|(_, _, _, line_index)| line_index == 1)
            })
            .expect("must find the '+two' hunk line");
        let start = doc.buffer().line_index.get_start(target_line).unwrap();
        let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
    }
    editor.git_status_cursor_action("stage");
    drain_jobs(&mut editor);

    let status = crate::git::run_checked(dir.path(), &["status", "--porcelain=v2"]).unwrap();
    assert!(
        status.contains("AM") && status.contains("new.txt"),
        "{status}"
    );

    let staged = crate::git::run_checked(
        dir.path(),
        &["diff", "--no-ext-diff", "--cached", "--", "new.txt"],
    )
    .unwrap();
    assert!(staged.contains("new file mode"), "{staged}");
    assert!(staged.contains("+two"), "{staged}");
    assert!(
        !staged.contains("+one"),
        "only the selected line should be staged: {staged}"
    );
    assert!(
        !staged.contains("+three"),
        "only the selected line should be staged: {staged}"
    );

    let worktree_content = std::fs::read_to_string(dir.path().join("new.txt")).unwrap();
    assert_eq!(
        worktree_content, "one\ntwo\nthree\n",
        "worktree must stay untouched by staging"
    );
}

#[test]
fn discard_on_an_untracked_files_hunk_line_is_not_supported_and_leaves_it_untouched() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("new.txt"), "one\ntwo\nthree\n").unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);

    let doc_id = editor.active_document_id();
    {
        let doc = editor.document_manager.get_document_mut(doc_id).unwrap();
        let entry_line = (0..doc.buffer().get_total_lines())
            .find(|&l| {
                doc.annotations
                    .git_status_entry_at_line(l)
                    .is_some_and(|(path, section, _)| path == "new.txt" && section == "untracked")
            })
            .expect("must find the untracked new.txt entry line");
        let start = doc.buffer().line_index.get_start(entry_line).unwrap();
        let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
    }
    editor.git_status_toggle_expand();
    drain_jobs(&mut editor);

    {
        let doc = editor.document_manager.get_document_mut(doc_id).unwrap();
        let target_line = (0..doc.buffer().get_total_lines())
            .find(|&l| {
                doc.annotations
                    .git_hunk_line_at_line(l)
                    .is_some_and(|(_, _, _, line_index)| line_index == 1)
            })
            .expect("must find the '+two' hunk line");
        let start = doc.buffer().line_index.get_start(target_line).unwrap();
        let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
    }
    editor.git_status_cursor_action("discard");
    drain_jobs(&mut editor);

    let status = crate::git::run_checked(dir.path(), &["status", "--porcelain=v2"]).unwrap();
    assert!(
        status.contains("? new.txt"),
        "must stay fully untracked and untouched: {status}"
    );
    let worktree_content = std::fs::read_to_string(dir.path().join("new.txt")).unwrap();
    assert_eq!(worktree_content, "one\ntwo\nthree\n");
}

#[test]
fn open_git_blame_populates_one_line_per_source_line() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    let source_window_id = editor.split_tree.focused_window_id();
    let source_doc_id = editor.active_document_id();
    editor.open_git(crate::git::query::GitQuery::new([
        "blame".to_string(),
        "--".to_string(),
        dir.path().join("tracked.txt").display().to_string(),
    ]));
    drain_jobs(&mut editor);

    let blame_window_id = editor.split_tree.focused_window_id();
    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    let blame_doc_id = doc.id;
    assert!(doc.is_git_blame());
    let text = doc.buffer().to_string();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "tracked.txt has 2 lines: {text}");
    for line in &lines {
        assert!(line.contains('('), "expected author/date parens: {line}");
        let timestamp = line
            .strip_suffix(')')
            .and_then(|line| line.rsplit_once(' ').map(|(_, timestamp)| timestamp))
            .unwrap();
        assert!(
            timestamp.contains(':'),
            "blame timestamp must include time: {line}"
        );
        assert!(
            !line.contains("line one"),
            "blame must not duplicate source: {line}"
        );
        assert!(
            !line.contains("line two"),
            "blame must not duplicate source: {line}"
        );
    }
    let colors = doc.annotations.text_colors();
    assert_eq!(
        colors.len(),
        lines.len() * 3,
        "each blame row must color its SHA, author, and date"
    );
    for color in [
        crate::color::Color::Cyan,
        crate::color::Color::Blue,
        crate::color::Color::DarkGrey,
    ] {
        assert!(
            colors.iter().any(|(_, actual)| *actual == color),
            "missing blame metadata color {color:?}"
        );
    }

    let layouts = editor.split_tree.compute_layout(23, 80);
    let blame_layout = layouts
        .iter()
        .find(|l| l.window_id == blame_window_id)
        .unwrap();
    let source_layout = layouts
        .iter()
        .find(|l| l.window_id == source_window_id)
        .unwrap();
    assert!(
        blame_layout.col < source_layout.col,
        "blame must open to the left of its linked source"
    );

    assert!(editor.swap_windows());
    assert_eq!(editor.split_tree.focused_window_id(), source_window_id);
    assert_eq!(editor.active_document_id(), source_doc_id);
    assert_eq!(editor.git_blame_partner_window_id(), Some(blame_window_id));
    editor.focus_previous_window();
    assert_eq!(editor.active_document_id(), blame_doc_id);
    assert_eq!(editor.git_blame_partner_window_id(), Some(source_window_id));
}

#[test]
fn git_blame_uses_a_third_of_its_parent_split_width() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    let source_window_id = editor.split_tree.focused_window_id();
    let source_doc_id = editor.active_document_id();
    editor
        .split_window_beside(
            source_window_id,
            crate::split::tree::SplitDirection::Vertical,
            source_doc_id,
        )
        .unwrap();
    editor.focus_window(source_window_id);
    let parent_width = editor
        .split_tree
        .compute_layout(23, 160)
        .iter()
        .find(|layout| layout.window_id == source_window_id)
        .unwrap()
        .cols;

    editor.open_git(crate::git::query::GitQuery::new([
        "blame".to_string(),
        "--".to_string(),
        dir.path().join("tracked.txt").display().to_string(),
    ]));
    drain_jobs(&mut editor);

    let blame_window_id = editor.split_tree.focused_window_id();
    let layouts = editor.split_tree.compute_layout(23, 160);
    let blame_layout = layouts
        .iter()
        .find(|layout| layout.window_id == blame_window_id)
        .unwrap();

    assert_eq!(
        blame_layout.cols,
        parent_width * 33 / 100,
        "blame must occupy 33% of the source split"
    );
}

fn assert_blame_spacer_rows(
    editor: &Editor<MockTerminal>,
    blame_doc_id: crate::document::DocumentId,
) -> (usize, usize) {
    let doc = editor.document_manager.get_document(blame_doc_id).unwrap();
    let first = doc.annotations.git_blame_line_for_source_line(0).unwrap();
    let second = doc.annotations.git_blame_line_for_source_line(1).unwrap();
    assert!(
        second > first + 1,
        "wrapped source line must insert blank blame rows"
    );
    let rendered = doc.buffer().to_string();
    let rendered_lines: Vec<_> = rendered.lines().collect();
    for spacer in first + 1..second {
        assert_eq!(
            rendered_lines.get(spacer).copied().unwrap_or_default(),
            "",
            "blame continuation row {spacer} must be empty"
        );
        assert!(
            doc.annotations.git_blame_sha_at_line(spacer).is_none(),
            "blame continuation rows must not be actionable"
        );
    }
    (first, second)
}

fn move_cursor(editor: &mut Editor<MockTerminal>, motion: crate::action::Motion) {
    editor.handle_action(&crate::action::Action::Editor(
        crate::action::EditorAction::Move(motion),
    ));
}

#[test]
fn git_blame_inserts_and_skips_source_soft_wrap_spacers() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    let path = dir.path().join("tracked.txt");
    let long_line = "wrapped ".repeat(30);
    std::fs::write(&path, format!("{long_line}\nsecond\n{long_line}\n")).unwrap();
    crate::git::run_checked(dir.path(), &["commit", "-am", "wrap line", "--quiet"]).unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &path);
    let source_window_id = editor.split_tree.focused_window_id();
    editor.open_git(crate::git::query::GitQuery::new([
        "blame".to_string(),
        "--".to_string(),
        path.display().to_string(),
    ]));
    drain_jobs(&mut editor);
    editor.update_and_render().unwrap();

    let blame_doc_id = editor.active_document_id();
    let (first_source_line, second_source_line) = assert_blame_spacer_rows(&editor, blame_doc_id);
    assert_eq!(first_source_line, 0);

    move_cursor(&mut editor, crate::action::Motion::Down);
    let doc = editor.document_manager.get_document(blame_doc_id).unwrap();
    assert_eq!(doc.buffer().get_line(), second_source_line);
    assert_eq!(
        doc.annotations
            .git_blame_source_line_at_line(doc.buffer().get_line()),
        Some(1)
    );
    let source_window = editor.split_tree.get_window(source_window_id).unwrap();
    assert_eq!(
        editor
            .document_manager
            .get_document(source_window.document_id)
            .unwrap()
            .buffer()
            .get_line(),
        1,
        "source cursor must follow the selected blame metadata row"
    );

    move_cursor(&mut editor, crate::action::Motion::Up);
    assert_eq!(
        editor
            .document_manager
            .get_document(blame_doc_id)
            .unwrap()
            .buffer()
            .get_line(),
        first_source_line,
        "k must skip every blank continuation row"
    );

    for _ in 0..2 {
        move_cursor(&mut editor, crate::action::Motion::Down);
    }
    let last_metadata_line = editor
        .document_manager
        .get_document(blame_doc_id)
        .unwrap()
        .annotations
        .git_blame_line_for_source_line(2)
        .unwrap();
    assert_eq!(
        editor
            .document_manager
            .get_document(blame_doc_id)
            .unwrap()
            .buffer()
            .get_line(),
        last_metadata_line
    );
    move_cursor(&mut editor, crate::action::Motion::Down);
    assert_eq!(
        editor
            .document_manager
            .get_document(blame_doc_id)
            .unwrap()
            .buffer()
            .get_line(),
        last_metadata_line,
        "j at the last metadata row must not enter trailing wrap spacers"
    );

    editor.term.size = (24, 160);
    editor.update_and_render().unwrap();
    let widened_doc = editor.document_manager.get_document(blame_doc_id).unwrap();
    let widened_second = widened_doc
        .annotations
        .git_blame_line_for_source_line(1)
        .unwrap();
    assert!(
        widened_second < second_source_line,
        "widening the source pane must remove obsolete blame spacer rows"
    );
    assert_eq!(
        widened_doc
            .annotations
            .git_blame_source_line_at_line(widened_doc.buffer().get_line()),
        Some(2),
        "blame selection must stay on the same source line while reflowing"
    );
}
#[test]

fn git_blame_keeps_source_scrolled_to_its_logical_line() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    let path = dir.path().join("tracked.txt");
    let mut content = String::new();
    for line in 0..80 {
        let _ = writeln!(content, "line {line}");
    }
    std::fs::write(&path, content).unwrap();
    crate::git::run_checked(dir.path(), &["commit", "-am", "add lines", "--quiet"]).unwrap();

    let mut editor = create_editor();
    editor
        .set_option(
            "editor.soft_wrap",
            Some("false"),
            crate::command_line::settings::resolver::OptionScope::Global,
        )
        .unwrap();
    open_and_load(&mut editor, &path);
    let source_window_id = editor.split_tree.focused_window_id();
    editor.open_git(crate::git::query::GitQuery::new([
        "blame".to_string(),
        "--".to_string(),
        path.display().to_string(),
    ]));
    drain_jobs(&mut editor);
    let offset = editor
        .active_document()
        .buffer()
        .line_index
        .get_start(40)
        .unwrap();
    editor
        .active_document()
        .set_cursor(offset, crate::document::ops::CursorCause::User)
        .unwrap();
    editor.update_and_render().unwrap();

    let blame_window_id = editor.split_tree.focused_window_id();
    let blame_line = editor.active_document().buffer().get_line();
    let source_window = editor.split_tree.get_window(source_window_id).unwrap();
    let source_line = editor
        .document_manager
        .get_document(source_window.document_id)
        .unwrap()
        .buffer()
        .get_line();
    assert_eq!(source_line, blame_line);
    assert_eq!(
        source_window.viewport.top_line(),
        editor
            .split_tree
            .get_window(blame_window_id)
            .unwrap()
            .viewport
            .top_line()
    );
    assert!(
        source_window.viewport.top_line() > 0,
        "cursor movement must scroll both linked panes (blame line {blame_line})"
    );

    editor.focus_window(source_window_id);
    let offset = editor
        .active_document()
        .buffer()
        .line_index
        .get_start(39)
        .unwrap();
    editor
        .active_document()
        .set_cursor(offset, crate::document::ops::CursorCause::User)
        .unwrap();
    editor.update_and_render().unwrap();

    let (blame_doc_id, blame_top_line) = {
        let window = editor.split_tree.get_window(blame_window_id).unwrap();
        (window.document_id, window.viewport.top_line())
    };
    let source_top_line = editor
        .split_tree
        .get_window(source_window_id)
        .unwrap()
        .viewport
        .top_line();
    let blame_line = editor
        .document_manager
        .get_document(blame_doc_id)
        .unwrap()
        .buffer()
        .get_line();
    let source_line = editor.active_document().buffer().get_line();
    assert_eq!(blame_line, source_line);
    assert_eq!(blame_top_line, source_top_line);
}
#[test]
fn git_blame_replay_renders_metadata_to_the_left_of_source() {
    use crate::replay::backend::ReplayBackend;

    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    let path = dir.path().join("tracked.txt");
    let backend = ReplayBackend::new(Vec::new(), 24, 160);
    let mut editor = Editor::with_file(backend, Some(&path.display().to_string())).unwrap();
    editor.state.settings.motion = crate::motion::MotionSettings::STILL;
    drain_jobs_replay(&mut editor);

    let keys = crate::key::notation::parse_key_sequence(":G blame<CR>").unwrap();
    editor.term.push_keys(keys.clone());
    for _ in keys {
        editor.tick().unwrap();
    }
    drain_jobs_replay(&mut editor);

    let metadata_sha = editor
        .active_document()
        .buffer()
        .to_string()
        .lines()
        .next()
        .unwrap()
        .get(..8)
        .expect("sha prefix")
        .to_owned();
    editor.update_and_render().unwrap();
    let rows = editor.render_system.compositor.rows();
    let cols = editor.render_system.compositor.cols();
    let cells = editor.render_system.compositor.get_composited_slice();
    let screen = (0..rows)
        .map(|row| {
            (0..cols)
                .map(|col| cells[row * cols + col].to_char())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let line = screen
        .lines()
        .find(|line| line.contains("line one"))
        .unwrap();
    let metadata_col = line.find(&metadata_sha).unwrap();
    let source_col = line.find("line one").unwrap();

    assert!(
        metadata_col < source_col,
        "blame metadata must render left of its linked source:\n{screen}"
    );
    assert_eq!(
        line.matches("line one").count(),
        1,
        "source text must appear only in the source pane:\n{screen}"
    );
    for color in [
        crate::color::Color::Cyan,
        crate::color::Color::Blue,
        crate::color::Color::DarkGrey,
    ] {
        assert!(
            cells.iter().any(|cell| cell.fg == Some(color)),
            "blame metadata color {color:?} must reach the rendered pane"
        );
    }
}

#[test]
fn git_blame_walk_back_re_blames_at_the_parent_commit() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("tracked.txt"), "line ONE\nline two\n").unwrap();
    crate::git::run_checked(dir.path(), &["commit", "-am", "edit line one", "--quiet"]).unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    let source_window_id = editor.split_tree.focused_window_id();
    let source_doc_id = editor.active_document_id();
    editor.open_git(crate::git::query::GitQuery::new([
        "blame".to_string(),
        "--".to_string(),
        dir.path().join("tracked.txt").display().to_string(),
    ]));
    drain_jobs(&mut editor);

    let doc_id = editor.active_document_id();
    let before_sha = editor
        .document_manager
        .get_document(doc_id)
        .unwrap()
        .annotations
        .git_blame_sha_at_line(0)
        .unwrap();

    editor.handle_action(&crate::action::Action::Buffer("git_blame:walk_back".into()));
    drain_jobs(&mut editor);

    let doc = editor.document_manager.get_document(doc_id).unwrap();
    let after_sha = doc.annotations.git_blame_sha_at_line(0).unwrap();
    assert_ne!(
        before_sha, after_sha,
        "walk-back must re-blame at an earlier commit"
    );
    let historical_doc_id = editor
        .split_tree
        .get_window(source_window_id)
        .unwrap()
        .document_id;
    assert_ne!(historical_doc_id, source_doc_id);
    assert!(editor
        .document_manager
        .get_document(historical_doc_id)
        .unwrap()
        .buffer()
        .to_string()
        .contains("line one"));
    assert_eq!(
        editor.active_document_id(),
        doc_id,
        "creating the historical source buffer must not steal focus from blame"
    );

    editor.handle_action(&crate::action::Action::Buffer(
        "git_blame:walk_forward".into(),
    ));
    drain_jobs(&mut editor);
    assert_eq!(
        editor
            .split_tree
            .get_window(source_window_id)
            .unwrap()
            .document_id,
        source_doc_id
    );
}

#[test]
fn git_blame_walk_back_on_the_root_commit_shows_a_notice_instead_of_a_raw_git_error() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new([
        "blame".to_string(),
        "--".to_string(),
        dir.path().join("tracked.txt").display().to_string(),
    ]));
    drain_jobs(&mut editor);
    let doc_id = editor.active_document_id();

    let before_sha = editor
        .document_manager
        .get_document(doc_id)
        .unwrap()
        .annotations
        .git_blame_sha_at_line(0)
        .unwrap();

    editor.handle_action(&crate::action::Action::Buffer("git_blame:walk_back".into()));
    drain_jobs(&mut editor);

    let doc = editor.document_manager.get_document(doc_id).unwrap();
    let after_sha = doc.annotations.git_blame_sha_at_line(0).unwrap();
    assert_eq!(
        before_sha, after_sha,
        "the root commit's blame must be unchanged"
    );
    let at_commit_is_none = doc.git_blame_at_commit().is_none();
    assert!(
        at_commit_is_none,
        "must not record a walk-back target that was refused"
    );
}

#[test]
fn git_blame_walk_back_from_a_middle_line_re_blames_that_lines_own_history() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("tracked.txt"), "line one\nline TWO\n").unwrap();
    crate::git::run_checked(dir.path(), &["commit", "-am", "edit line two", "--quiet"]).unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new([
        "blame".to_string(),
        "--".to_string(),
        dir.path().join("tracked.txt").display().to_string(),
    ]));
    drain_jobs(&mut editor);
    let doc_id = editor.active_document_id();

    let before_sha = editor
        .document_manager
        .get_document(doc_id)
        .unwrap()
        .annotations
        .git_blame_sha_at_line(1)
        .unwrap();

    {
        let doc = editor.document_manager.get_document_mut(doc_id).unwrap();
        let start = doc.buffer().line_index.get_start(1).unwrap();
        let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
    }
    editor.handle_action(&crate::action::Action::Buffer("git_blame:walk_back".into()));
    drain_jobs(&mut editor);

    let doc = editor.document_manager.get_document(doc_id).unwrap();
    let after_sha = doc.annotations.git_blame_sha_at_line(1).unwrap();
    assert_ne!(
        before_sha, after_sha,
        "walk-back from line 1 must re-blame at its parent commit"
    );
}

#[test]
fn open_git_log_lists_commits_and_expand_shows_git_show_body() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["log"]));
    drain_jobs(&mut editor);

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(doc.is_git_log());
    let text = doc.buffer().to_string();
    assert!(text.contains("init"), "{text}");

    editor.git_log_toggle_expand();
    drain_jobs(&mut editor);

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    let text = doc.buffer().to_string();
    assert!(
        text.contains("tracked.txt"),
        "expanded git show should mention the changed file: {text}"
    );
}

#[test]
fn git_command_without_a_view_shows_gits_output() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::parse("cat-file -p HEAD"));
    drain_jobs(&mut editor);

    let doc = editor.active_document();
    assert_eq!(doc.display_name(), "[Git: cat-file -p HEAD]");
    let text = doc.buffer().to_string();
    assert!(text.contains("init"), "{text}");
}

#[test]
fn bare_git_command_opens_the_status_buffer() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::parse(""));
    drain_jobs(&mut editor);

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(
        doc.is_git_status(),
        "bare :Git must open the status buffer: {:?}",
        doc.kind
    );
}

#[test]
fn bare_git_log_command_opens_the_log_buffer() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::parse("log"));
    drain_jobs(&mut editor);

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(
        doc.is_git_log(),
        "bare :Git log must open the log buffer: {:?}",
        doc.kind
    );
}

#[test]
fn git_diff_command_shows_the_patch_for_its_arguments() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("tracked.txt"), "line ONE\nline two\n").unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::parse("diff"));
    drain_jobs(&mut editor);
    let text = editor.active_document().buffer().to_string();
    assert!(text.contains("line ONE"), "{text}");

    crate::git::run_checked(dir.path(), &["add", "tracked.txt"]).unwrap();
    editor.open_git(crate::git::query::GitQuery::parse("diff --cached"));
    drain_jobs(&mut editor);
    assert_eq!(
        editor.active_document().display_name(),
        "[Git: diff --cached]"
    );
    let text = editor.active_document().buffer().to_string();
    assert!(text.contains("line ONE"), "{text}");
}

#[test]
fn bare_git_blame_command_blames_the_active_file() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::parse("blame"));
    drain_jobs(&mut editor);

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(
        doc.is_git_blame(),
        "bare :Git blame must open the blame buffer: {:?}",
        doc.kind
    );
}

#[test]
fn git_blame_command_with_explicit_path_blames_that_file_not_the_active_one() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("other.txt"), "line one\nline two\n").unwrap();
    crate::git::run_checked(dir.path(), &["add", "other.txt"]).unwrap();
    crate::git::run_checked(dir.path(), &["commit", "-m", "add other", "--quiet"]).unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::parse("blame other.txt"));
    drain_jobs(&mut editor);

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(doc.is_git_blame(), "{:?}", doc.kind);
    assert_eq!(
        doc.display_name(),
        "[Git Blame] other.txt",
        "must blame the argument path, not the active file"
    );
}

#[test]
fn git_blame_command_keeps_its_flags_on_the_active_file() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::parse("blame -w"));
    drain_jobs(&mut editor);

    let doc = editor.active_document();
    assert!(doc.is_git_blame(), "{:?}", doc.kind);
    let (query, _) = doc.git_view_query().unwrap();
    assert_eq!(query.blame_target().flags, ["-w"]);
}

#[test]
fn git_log_with_a_range_is_the_same_log_view_and_reloads_its_range() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("tracked.txt"), "line one\nline 2\n").unwrap();
    crate::git::run_checked(dir.path(), &["commit", "-am", "second", "--quiet"]).unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::parse("log HEAD~1..HEAD"));
    drain_jobs(&mut editor);

    let doc = editor.active_document();
    assert!(doc.is_git_log(), "{:?}", doc.kind);
    let subjects = |doc: &crate::document::Document| -> Vec<String> {
        doc.git_log_commits()
            .unwrap()
            .iter()
            .map(|c| c.subject.clone())
            .collect()
    };
    assert_eq!(subjects(doc), ["second"]);

    let id = editor.active_document_id();
    editor.reload_document(id, false).unwrap();
    drain_jobs(&mut editor);
    assert_eq!(subjects(editor.active_document()), ["second"]);
}

#[test]
fn b_key_in_status_buffer_blames_the_file_under_cursor() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("tracked.txt"), "line ONE\nline two\n").unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);
    {
        let doc = editor
            .document_manager
            .get_document_mut(editor.active_document_id())
            .unwrap();
        let entry_line = (0..doc.buffer().get_total_lines())
            .find(|&l| doc.annotations.git_status_entry_at_line(l).is_some())
            .expect("must find an entry line");
        let start = doc.buffer().line_index.get_start(entry_line).unwrap();
        let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
    }

    editor.git_status_blame_cursor();
    drain_jobs(&mut editor);

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(doc.is_git_blame(), "{:?}", doc.kind);
}

#[test]
fn r_key_in_status_buffer_starts_a_rebase_onto_upstream() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    let branch = crate::git::run_checked(dir.path(), &["rev-parse", "--abbrev-ref", "HEAD"])
        .unwrap()
        .trim()
        .to_string();
    let upstream_root = tempfile::tempdir().unwrap();
    let upstream_dir = upstream_root.path().join("upstream-clone");
    crate::git::run_checked(
        dir.path(),
        &["clone", "--quiet", ".", upstream_dir.to_str().unwrap()],
    )
    .unwrap();
    crate::git::run_checked(
        dir.path(),
        &["remote", "add", "origin", upstream_dir.to_str().unwrap()],
    )
    .unwrap();
    crate::git::run_checked(dir.path(), &["fetch", "origin", "--quiet"]).unwrap();
    crate::git::run_checked(
        dir.path(),
        &[
            "branch",
            &format!("--set-upstream-to=origin/{branch}"),
            &branch,
        ],
    )
    .unwrap();
    std::fs::write(dir.path().join("new.txt"), "x\n").unwrap();
    crate::git::run_checked(dir.path(), &["add", "new.txt"]).unwrap();
    crate::git::run_checked(dir.path(), &["commit", "-m", "add new", "--quiet"]).unwrap();

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);

    editor.git_status_rebase_cursor();

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(doc.is_git_rebase_todo(), "{:?}", doc.kind);
}

#[test]
fn status_buffer_shows_head_summary_line_and_enter_opens_log() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);

    let doc_id = editor.active_document_id();
    let (head_line, text) = {
        let doc = editor.document_manager.get_document(doc_id).unwrap();
        let text = doc.buffer().to_string();
        let head_line = (0..doc.buffer().get_total_lines())
            .find(|&l| doc.annotations.is_git_status_head_at_line(l));
        (head_line, text)
    };
    assert!(
        text.contains("HEAD"),
        "expected a HEAD summary line: {text}"
    );
    let head_line = head_line.expect("HEAD line must be annotated as interactive");

    {
        let doc = editor.document_manager.get_document_mut(doc_id).unwrap();
        let start = doc.buffer().line_index.get_start(head_line).unwrap();
        let _ = doc.set_cursor(start, crate::document::ops::CursorCause::User);
    }
    editor.git_status_select();
    drain_jobs(&mut editor);

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(
        doc.is_git_log(),
        "Enter on the HEAD line must open the Log browser: {:?}",
        doc.kind
    );
}

#[test]
fn space_g_key_resolves_to_git_status_with_no_prefix_ambiguity() {
    use crate::action::{Action, EditorAction};
    use crate::key::Key;
    use crate::keymap::trie::MatchResult;
    use crate::keymap::KeyContext;

    let editor = create_editor();
    match editor
        .keymap
        .lookup(KeyContext::Normal, &[Key::char(' '), Key::char('g')])
    {
        MatchResult::Exact(Action::Editor(EditorAction::GitStatus)) => {}
        other => panic!("expected '<Space>g' to resolve to GitStatus, got {other:?}"),
    }
    match editor
        .keymap
        .lookup(KeyContext::Normal, &[Key::char('g'), Key::char('r')])
    {
        MatchResult::Exact(Action::Editor(EditorAction::LspReferences)) => {}
        other => panic!("expected bare 'gr' to still resolve to LspReferences, got {other:?}"),
    }
}

#[test]
fn git_blame_and_log_buffers_block_insert_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new([
        "blame".to_string(),
        "--".to_string(),
        dir.path().join("tracked.txt").display().to_string(),
    ]));
    drain_jobs(&mut editor);

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(doc.is_read_only(), "GitBlame must be read-only");
    let before = doc.buffer().to_string();
    editor.handle_mode_management(crate::command::Command::BeginInsert(
        crate::command::InsertEntry::AtCursor,
    ));
    assert_eq!(
        editor.current_mode,
        crate::mode::Mode::Normal,
        "i must not enter Insert on GitBlame"
    );
    assert!(!editor.execute_buffer_command(crate::command::Command::DeleteRows(1)));
    assert_eq!(
        editor.active_document().buffer().to_string(),
        before,
        "dd must not mutate GitBlame"
    );

    editor.open_git(crate::git::query::GitQuery::new(["log"]));
    drain_jobs(&mut editor);
    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(doc.is_read_only(), "GitLog must be read-only");
    let before = doc.buffer().to_string();
    editor.handle_mode_management(crate::command::Command::BeginInsert(
        crate::command::InsertEntry::AtCursor,
    ));
    assert_eq!(
        editor.current_mode,
        crate::mode::Mode::Normal,
        "i must not enter Insert on GitLog"
    );
    assert!(!editor.execute_buffer_command(crate::command::Command::DeleteRows(1)));
    assert_eq!(
        editor.active_document().buffer().to_string(),
        before,
        "dd must not mutate GitLog"
    );
}

#[test]
fn bare_git_show_command_opens_log_with_head_expanded() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::parse("show"));
    drain_jobs(&mut editor);

    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(
        doc.git_log_expanded().is_some(),
        "HEAD's commit must already be expanded"
    );
    assert!(
        doc.git_log_expanded_body().is_some(),
        "the expanded commit's git show body must be populated"
    );
}

#[test]
fn running_a_git_command_from_the_command_line_returns_to_normal_mode() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));

    for cmd in ["G", "Git log", "Git log -1"] {
        editor.current_mode = crate::mode::Mode::Command;
        editor.execute_command_line(cmd);
        drain_jobs(&mut editor);
        assert_eq!(
            editor.current_mode,
            crate::mode::Mode::Normal,
            "':{cmd}' must return to Normal mode, closing the command-line window"
        );
    }
}

#[test]
fn g_question_mark_opens_a_read_only_help_buffer_for_each_git_buffer_kind() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));

    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);
    editor.open_git_help();
    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    assert!(doc.is_read_only(), "help buffer must be read-only");
    let text = doc.buffer().to_string();
    assert!(text.contains("Git Status"), "expected status help: {text}");
    assert!(
        text.contains("s       stage"),
        "expected an 's' entry: {text}"
    );

    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new([
        "blame".to_string(),
        "--".to_string(),
        dir.path().join("tracked.txt").display().to_string(),
    ]));
    drain_jobs(&mut editor);
    editor.open_git_help();
    let text = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap()
        .buffer()
        .to_string();
    assert!(text.contains("Git Blame"), "expected blame help: {text}");
    assert!(
        text.contains("blame parent"),
        "expected the walk-back entry: {text}"
    );

    editor.open_git(crate::git::query::GitQuery::new(["log"]));
    drain_jobs(&mut editor);
    editor.open_git_help();
    let text = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap()
        .buffer()
        .to_string();
    assert!(text.contains("Git Log"), "expected log help: {text}");
}

#[test]
fn g_question_mark_key_sequence_resolves_to_git_help() {
    use crate::action::{Action, EditorAction};
    use crate::key::Key;
    use crate::keymap::trie::MatchResult;
    use crate::keymap::KeyContext;

    let editor = create_editor();
    for ctx in [
        KeyContext::Buffer(crate::document::runtime::BufferKindId::GIT_STATUS),
        KeyContext::Buffer(crate::document::runtime::BufferKindId::GIT_BLAME),
        KeyContext::Buffer(crate::document::runtime::BufferKindId::GIT_LOG),
        KeyContext::Buffer(crate::document::runtime::BufferKindId::GIT_REBASE_TODO),
    ] {
        let result = editor.keymap.lookup(ctx, &[Key::char('g'), Key::char('?')]);
        match result {
            MatchResult::Exact(Action::Editor(EditorAction::GitHelp)) => {}
            other => panic!("expected 'g?' to resolve to GitHelp in {ctx:?}, got {other:?}"),
        }
    }
}

#[test]
fn expanding_a_hunk_via_real_keys_lets_one_j_reach_the_first_hunk_line() {
    use crate::replay::backend::ReplayBackend;

    fn send<W: std::io::Write>(editor: &mut Editor<ReplayBackend<W>>, seq: &str) {
        let keys = crate::key::notation::parse_key_sequence(seq).unwrap();
        editor.term.push_keys(keys.clone());
        for _ in &keys {
            editor.tick().unwrap();
        }
        drain_jobs_replay(editor);
    }

    let dir = tempfile::tempdir().unwrap();
    crate::git::run_checked(dir.path(), &["init", "--quiet"]).unwrap();
    crate::git::run_checked(dir.path(), &["config", "user.email", "t@example.com"]).unwrap();
    crate::git::run_checked(dir.path(), &["config", "user.name", "T"]).unwrap();
    std::fs::write(dir.path().join("multi.txt"), "a\nb\nc\nd\ne\nf\n").unwrap();
    crate::git::run_checked(dir.path(), &["add", "multi.txt"]).unwrap();
    crate::git::run_checked(dir.path(), &["commit", "-m", "init", "--quiet"]).unwrap();
    std::fs::write(dir.path().join("multi.txt"), "A\nb\nc\nD\ne\nf\n").unwrap();

    let backend = ReplayBackend::new(Vec::new(), 40, 120);
    let mut editor = Editor::with_file(
        backend,
        Some(&dir.path().join("multi.txt").display().to_string()),
    )
    .unwrap();
    drain_jobs_replay(&mut editor);

    send(&mut editor, "<Space>g");
    send(&mut editor, "j"); // skip the interactive HEAD summary line
    send(&mut editor, "j"); // land on the multi.txt entry
    let entry_line = {
        let doc = editor.active_document();
        doc.buffer().line_index.get_line_at(doc.buffer().cursor())
    };

    send(&mut editor, "=");
    let line_after_expand = {
        let doc = editor.active_document();
        doc.buffer().line_index.get_line_at(doc.buffer().cursor())
    };
    assert_eq!(
        line_after_expand, entry_line,
        "expand must leave the cursor on the entry it just expanded, not reset to line 0"
    );

    send(&mut editor, "j");
    let doc = editor.active_document();
    let line = doc.buffer().line_index.get_line_at(doc.buffer().cursor());
    assert!(
        doc.annotations.git_hunk_line_at_line(line).is_some(),
        "a single 'j' after expand must land directly on the first hunk line: line={line}, buffer=\n{}",
        doc.buffer()
    );

    send(&mut editor, "s");
    let staged =
        crate::git::run_checked(dir.path(), &["diff", "--no-ext-diff", "--cached"]).unwrap();
    let worktree = crate::git::run_checked(dir.path(), &["diff", "--no-ext-diff"]).unwrap();
    assert!(
        staged.contains("-a") && staged.contains("+A"),
        "expected 'a'->'A' staged: {staged}"
    );
    assert!(
        !staged.contains("-d") && !staged.contains("+D"),
        "'d'->'D' must stay unstaged: {staged}"
    );
    assert!(
        worktree.contains("-d") && worktree.contains("+D"),
        "expected 'd'->'D' still unstaged: {worktree}"
    );
}

fn drain_jobs_replay<W: std::io::Write>(
    editor: &mut Editor<crate::replay::backend::ReplayBackend<W>>,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match editor
            .job_manager
            .receiver()
            .recv_timeout(Duration::from_millis(50))
        {
            Ok(msg) => {
                editor.handle_job_message(msg);
            }
            Err(_) => {
                if !editor.job_manager.any_job_thread_alive() {
                    break;
                }
            }
        }
        if Instant::now() >= deadline {
            break;
        }
    }
}

#[test]
fn bug_g_lands_past_trailing_newline() {
    use crate::replay::backend::ReplayBackend;

    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());
    std::fs::write(dir.path().join("new.txt"), "hello\n").unwrap();

    let backend = ReplayBackend::new(Vec::new(), 24, 80);
    let path = dir.path().join("tracked.txt").display().to_string();
    let mut editor = Editor::with_file(backend, Some(&path)).unwrap();
    drain_jobs_replay(&mut editor);
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs_replay(&mut editor);

    let keys = crate::key::notation::parse_key_sequence("G").unwrap();
    editor.term.push_keys(keys.clone());
    for _ in &keys {
        editor.tick().unwrap();
    }

    let buf = editor.active_document().buffer();
    assert!(buf.to_string().ends_with('\n'));
    assert_eq!(buf.get_line() + 2, buf.get_total_lines());
}

#[test]
fn reload_on_git_status_buffer_refreshes_entries_via_native_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["status"]));
    drain_jobs(&mut editor);
    let text_before = editor.active_document().buffer().to_string();
    assert!(!text_before.contains("fresh.txt"));

    std::fs::write(dir.path().join("fresh.txt"), "content\n").unwrap();

    editor.open_file(None, false).unwrap();
    drain_jobs(&mut editor);

    let text_after = editor.active_document().buffer().to_string();
    assert!(
        text_after.contains("fresh.txt"),
        "git status reload should show newly added file; text was: {text_after}"
    );
}

#[test]
fn reload_on_git_log_buffer_refreshes_entries_via_native_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    open_and_load(&mut editor, &dir.path().join("tracked.txt"));
    editor.open_git(crate::git::query::GitQuery::new(["log"]));
    drain_jobs(&mut editor);

    let text_before = editor.active_document().buffer().to_string();
    assert!(!text_before.contains("second commit"));

    crate::git::run_checked(
        dir.path(),
        &["commit", "--allow-empty", "-m", "second commit", "--quiet"],
    )
    .unwrap();

    editor.open_file(None, false).unwrap();
    drain_jobs(&mut editor);

    let text_after = editor.active_document().buffer().to_string();
    assert!(
        text_after.contains("second commit"),
        "git log reload should show newly added commit; text was: {text_after}"
    );
}

#[test]
fn reload_on_git_blame_buffer_refreshes_entries_via_native_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    init_repo_with_commit(dir.path());

    let mut editor = create_editor();
    let path = dir.path().join("tracked.txt");
    open_and_load(&mut editor, &path);
    editor.open_git(crate::git::query::GitQuery::new([
        "blame".to_string(),
        "--".to_string(),
        path.clone().display().to_string(),
    ]));
    drain_jobs(&mut editor);

    let lines_before = editor
        .active_document()
        .buffer()
        .to_string()
        .lines()
        .count();
    assert_eq!(lines_before, 2);

    std::fs::write(&path, "line one\nline two\nthird line added\n").unwrap();
    crate::git::run_checked(dir.path(), &["commit", "-am", "new line", "--quiet"]).unwrap();

    editor.open_file(None, false).unwrap();
    drain_jobs(&mut editor);

    let text_after = editor.active_document().buffer().to_string();
    let lines_after = text_after.lines().count();
    assert_eq!(
        lines_after, 3,
        "git blame reload should now have 3 lines; text was: {text_after}"
    );
}
