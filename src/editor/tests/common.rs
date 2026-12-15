use super::*;
use crate::document::ops::{Edit, EditSource};
use crate::test_utils::MockTerminal;

pub(super) fn create_editor() -> Editor<MockTerminal> {
    create_editor_sized(24, 80)
}

/// Motion is off so assertions see settled frames, not animation steps.
pub(super) fn create_editor_sized(rows: u16, cols: u16) -> Editor<MockTerminal> {
    let mut editor = Editor::new(MockTerminal::new(rows, cols)).unwrap();
    editor.state.settings.motion = crate::motion::MotionSettings::STILL;
    editor
}

pub(super) fn render_ascii(editor: &mut Editor<MockTerminal>) -> String {
    editor.update_and_render().unwrap();
    let rows = editor.render_system.compositor.rows();
    let cols = editor.render_system.compositor.cols();
    let cells = editor.render_system.compositor.get_composited_slice();
    (0..rows)
        .map(|r| {
            (0..cols)
                .map(|c| cells[r * cols + c].to_char())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn ring_text<T: crate::term::TerminalBackend>(
    editor: &Editor<T>,
    index: usize,
) -> Option<String> {
    editor.clipboard_ring.get(index).map(|clip| {
        clip.text()
            .iter()
            .copied()
            .map(crate::character::Character::to_char_lossy)
            .collect()
    })
}

pub(super) fn do_vsplit(editor: &mut Editor<MockTerminal>) {
    editor.do_split_window(
        crate::split::tree::SplitDirection::Vertical,
        crate::command_line::commands::types::SplitSubcommand::Current,
    );
    editor.update_and_render().unwrap();
}

pub(super) fn do_resize_pane(editor: &mut Editor<MockTerminal>, delta: i32) {
    editor.do_split_window(
        crate::split::tree::SplitDirection::Vertical,
        crate::command_line::commands::types::SplitSubcommand::Resize(delta),
    );
    editor.update_and_render().unwrap();
}

pub(super) fn set_content(editor: &mut Editor<MockTerminal>, text: &str) {
    editor
        .active_document()
        .replace_content(text, crate::document::ops::ContentKind::Render);
}

pub(super) fn divider_cols(screen: &str) -> Vec<usize> {
    screen
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .enumerate()
        .filter(|(_, c)| *c == '│')
        .map(|(i, _)| i)
        .collect()
}

pub(super) fn split_current(
    editor: &mut Editor<MockTerminal>,
    direction: crate::split::tree::SplitDirection,
) {
    editor.do_split_window(
        direction,
        crate::command_line::commands::types::SplitSubcommand::Current,
    );
}

pub(super) fn load_text(editor: &mut Editor<MockTerminal>, text: &str) {
    let doc = editor.active_document();
    let text = format!("{text}{}", doc.buffer());
    doc.replace_content(&text, crate::document::ops::ContentKind::Render);
}

pub(super) fn open_and_load(editor: &mut Editor<MockTerminal>, path: &std::path::Path) {
    editor
        .open_file(Some(path.display().to_string()), false)
        .unwrap();
    drain_jobs(editor);
}

pub(super) fn type_text(editor: &mut Editor<MockTerminal>, text: &str) {
    for c in text.chars() {
        editor
            .active_document()
            .edit(Edit::type_text(c), EditSource::User)
            .unwrap();
    }
}

pub(super) fn drain_jobs(editor: &mut Editor<MockTerminal>) {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Ok(msg) = editor
            .job_manager
            .receiver()
            .recv_timeout(Duration::from_millis(50))
        {
            editor.handle_job_message(msg);
        } else {
            if Instant::now() >= deadline {
                break;
            }
            if editor.job_manager.receiver().try_recv().is_err() {
                break;
            }
        }
    }
}

#[cfg(feature = "treesitter")]
pub(super) fn drain_jobs_until_idle(editor: &mut Editor<MockTerminal>) {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        while let Ok(msg) = editor
            .job_manager
            .receiver()
            .recv_timeout(Duration::from_millis(50))
        {
            editor.handle_job_message(msg);
        }
        if !editor.job_manager.any_job_thread_alive() || Instant::now() >= deadline {
            break;
        }
    }
}

#[cfg(feature = "treesitter")]
pub(super) fn ensure_syntax_parsed(editor: &mut Editor<MockTerminal>) {
    let has_tree = editor
        .active_document()
        .syntax
        .as_ref()
        .is_some_and(|s| s.tree.is_some());
    if has_tree {
        return;
    }
    let doc_id = editor.active_document().id;
    editor.finish_history_syntax(doc_id);
    drain_jobs_until_idle(editor);
}

pub(super) fn feed_keys(editor: &mut Editor<MockTerminal>, seq: &str) {
    use crate::action::{Action, EditorAction};
    use crate::key::Key;
    use crate::keymap::trie::MatchResult;
    use crate::keymap::KeyContext;

    let keys = crate::key::notation::parse_key_sequence(seq).expect("valid key sequence");
    for key in keys {
        if matches!(editor.current_mode, Mode::Search | Mode::Command) {
            if let Some(c) = key.text() {
                editor.state.append_to_command_line(c);
                continue;
            }
            if key == Key::ENTER {
                editor.handle_action(&Action::Editor(EditorAction::Submit));
                continue;
            }
        }

        let context = if editor.current_mode.is_visual() {
            KeyContext::Visual
        } else {
            KeyContext::Normal
        };
        if let MatchResult::Exact(action) | MatchResult::Ambiguous(action) =
            editor.keymap.lookup(context, &[key])
        {
            let action = action.clone();
            editor.handle_action(&action);
        }
    }
}

#[cfg(all(feature = "treesitter", feature = "plugins"))]
pub(super) fn measure_type(editor: &mut Editor<MockTerminal>, label: &str, n: usize) {
    use std::time::Instant;
    let mut times = Vec::with_capacity(n);
    for _ in 0..n {
        let t = Instant::now();
        editor.execute_buffer_command(crate::command::Command::TypeChar('x'));
        editor.update_and_render().unwrap();
        times.push(t.elapsed());
    }
    times.sort();
    let avg = times.iter().sum::<std::time::Duration>() / u32::try_from(n).unwrap_or(u32::MAX);
    eprintln!(
        "{label:<16} avg={avg:>9.2?} p50={:>9.2?} p95={:>9.2?} max={:>9.2?}",
        times[n / 2],
        times[n * 95 / 100],
        times[n - 1]
    );
}

pub(super) fn chars_of(s: &str) -> Vec<crate::key::Key> {
    s.chars().map(crate::key::Key::char).collect()
}

pub(super) fn compositor_ascii<T: crate::term::TerminalBackend>(editor: &mut Editor<T>) -> String {
    let rows = editor.render_system.compositor.rows();
    let cols = editor.render_system.compositor.cols();
    let cells = editor.render_system.compositor.get_composited_slice();
    (0..rows)
        .map(|r| {
            (0..cols)
                .map(|c| cells[r * cols + c].to_char())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) struct KeyQueue {
    inner: MockTerminal,
    queue: std::collections::VecDeque<crate::key::InputEvent>,
}

impl crate::term::TerminalBackend for KeyQueue {
    fn init(&mut self) -> Result<(), crate::error::RiftError> {
        self.inner.init()
    }
    fn deinit(&mut self) {
        self.inner.deinit();
    }
    fn poll(&mut self, _duration: std::time::Duration) -> Result<bool, crate::error::RiftError> {
        Ok(!self.queue.is_empty())
    }
    fn read_event(&mut self) -> Result<Option<crate::key::InputEvent>, crate::error::RiftError> {
        Ok(self.queue.pop_front())
    }
    fn write(&mut self, bytes: &[u8]) -> Result<(), crate::error::RiftError> {
        self.inner.write(bytes)
    }
    fn flush(&mut self) -> Result<(), crate::error::RiftError> {
        self.inner.flush()
    }
    fn get_size(&self) -> Result<crate::term::Size, crate::error::RiftError> {
        self.inner.get_size()
    }
    fn clear_screen(&mut self) -> Result<(), crate::error::RiftError> {
        self.inner.clear_screen()
    }
    fn move_cursor(&mut self, row: u16, col: u16) -> Result<(), crate::error::RiftError> {
        self.inner.move_cursor(row, col)
    }
    fn hide_cursor(&mut self) -> Result<(), crate::error::RiftError> {
        self.inner.hide_cursor()
    }
    fn show_cursor(&mut self) -> Result<(), crate::error::RiftError> {
        self.inner.show_cursor()
    }
    fn clear_to_end_of_line(&mut self) -> Result<(), crate::error::RiftError> {
        self.inner.clear_to_end_of_line()
    }
    fn set_cursor_shape(
        &mut self,
        shape: crate::term::CursorShape,
    ) -> Result<(), crate::error::RiftError> {
        self.inner.set_cursor_shape(shape)
    }
}

pub(super) fn editor_with_text(text: &str) -> Editor<KeyQueue> {
    let term = KeyQueue {
        inner: MockTerminal::new(24, 80),
        queue: std::collections::VecDeque::new(),
    };
    let mut editor = Editor::new(term).unwrap();
    let doc = editor.active_document();
    doc.replace_content(text, crate::document::ops::ContentKind::Render);
    doc.move_cursor(crate::action::Motion::StartOfFile);
    editor
}

pub(super) fn press(editor: &mut Editor<KeyQueue>, keys: &[crate::key::Key]) {
    send_events(
        editor,
        keys.iter().copied().map(crate::key::InputEvent::Key),
    );
}

pub(super) fn send_events(
    editor: &mut Editor<KeyQueue>,
    events: impl IntoIterator<Item = crate::key::InputEvent>,
) {
    editor.term.queue.extend(events);
    while editor.term.poll(std::time::Duration::ZERO).unwrap() {
        editor.tick().unwrap();
    }
}

pub(super) fn keys(seq: &str) -> Vec<crate::key::Key> {
    crate::key::notation::parse_key_sequence(seq).unwrap()
}
