use super::*;
use crate::editor::scheduler::KEY_SEQUENCE_TIMEOUT;
#[cfg(feature = "terminal_emulation")]
use crate::job_manager::{AsyncOpDomain, CancellationSignal, Job, JobMessage};
use crate::test_utils::MockTerminal;
use crate::time::FRAME_INTERVAL;
#[cfg(feature = "terminal_emulation")]
use crossbeam_channel::Sender;
use std::collections::VecDeque;
use std::time::Duration;

struct FrameTerminal {
    inner: MockTerminal,
    events: VecDeque<Option<InputEvent>>,
    polls: Vec<Duration>,
}

impl TerminalBackend for FrameTerminal {
    fn init(&mut self) -> Result<(), RiftError> {
        self.inner.init()
    }

    fn deinit(&mut self) {
        self.inner.deinit();
    }

    fn poll(&mut self, duration: Duration) -> Result<bool, RiftError> {
        self.polls.push(duration);
        Ok(!self.events.is_empty())
    }

    fn read_event(&mut self) -> Result<Option<InputEvent>, RiftError> {
        Ok(self.events.pop_front().flatten())
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), RiftError> {
        self.inner.write(bytes)
    }

    fn flush(&mut self) -> Result<(), RiftError> {
        self.inner.flush()
    }

    fn get_size(&self) -> Result<crate::term::Size, RiftError> {
        self.inner.get_size()
    }

    fn clear_screen(&mut self) -> Result<(), RiftError> {
        self.inner.clear_screen()
    }

    fn move_cursor(&mut self, row: u16, col: u16) -> Result<(), RiftError> {
        self.inner.move_cursor(row, col)
    }

    fn hide_cursor(&mut self) -> Result<(), RiftError> {
        self.inner.hide_cursor()
    }

    fn show_cursor(&mut self) -> Result<(), RiftError> {
        self.inner.show_cursor()
    }

    fn clear_to_end_of_line(&mut self) -> Result<(), RiftError> {
        self.inner.clear_to_end_of_line()
    }

    fn set_cursor_shape(&mut self, shape: crate::term::CursorShape) -> Result<(), RiftError> {
        self.inner.set_cursor_shape(shape)
    }
}

fn editor() -> Editor<FrameTerminal> {
    let terminal = FrameTerminal {
        inner: MockTerminal::new(24, 80),
        events: VecDeque::new(),
        polls: Vec::new(),
    };
    let mut editor = Editor::new(terminal).unwrap();
    editor.state.settings.motion = crate::motion::MotionSettings::STILL;
    editor
        .set_option(
            "editor.poll_rate",
            Some("1000"),
            crate::command_line::settings::resolver::OptionScope::Global,
        )
        .unwrap();
    editor.last_notification_generation = editor.state.notifications.generation;
    editor.term.inner.clear();
    editor.term.polls.clear();
    editor
}

#[test]
fn input_batch_yields_to_pending_work_and_flushes_the_tail() {
    let mut editor = editor();
    editor
        .term
        .events
        .push_back(Some(InputEvent::Key(Key::char('i'))));
    let text = "abcd".repeat(INPUT_BATCH);
    editor
        .term
        .events
        .extend(text.chars().map(|c| Some(InputEvent::Key(Key::char(c)))));
    editor.term.events.push_back(None);
    editor.tick().unwrap();
    assert!(!editor.term.events.is_empty());
    assert!(editor.term.inner.flushes > 0);
    while !editor.term.events.is_empty() {
        editor.tick().unwrap();
    }
    assert_eq!(editor.active_document().buffer().to_string(), text);
    assert!(editor.term.inner.get_written_string().contains("abcd"));
}

#[cfg(feature = "plugins")]
#[test]
fn idle_timer_only_paints_visible_mutations() {
    let mut editor = editor();
    editor.scheduler.last_frame_at = None;
    assert!(editor
        .plugin_host
        .lua_exec("rift.defer(function() _G.fired = true end)")
        .is_none());
    editor.tick().unwrap();
    assert!(editor.plugin_host.lua_exec("assert(_G.fired)").is_none());
    assert_eq!(editor.term.inner.flushes, 0);
    assert!(editor
        .plugin_host
        .lua_exec("rift.defer(function() rift.notify('visible', 'info') end)")
        .is_none());
    editor.tick().unwrap();
    assert!(editor.term.inner.get_written_string().contains("visible"));
}

#[test]
fn hidden_progress_does_not_paint_but_the_messages_view_updates() {
    let mut editor = editor();
    editor.scheduler.last_frame_at = None;
    editor.state.notifications.log_job_event(
        1,
        crate::notification::JobEventKind::Started,
        false,
        "background",
    );
    editor.tick().unwrap();
    assert_eq!(editor.term.inner.flushes, 0);
    editor.open_messages(true);
    editor.update_and_render().unwrap();
    editor.term.inner.clear();
    editor.scheduler.last_frame_at = None;
    editor.state.notifications.log_job_event(
        1,
        crate::notification::JobEventKind::Finished,
        false,
        "complete",
    );
    editor.tick().unwrap();
    assert!(editor.term.inner.get_written_string().contains("complete"));
}

#[test]
fn terminal_frame_delay_respects_exact_frame_boundary() {
    let mut editor = editor();
    let start = crate::time::Instant::now();
    editor.scheduler.last_frame_at = Some(start);
    editor.scheduler.background_frame_pending = true;

    assert_eq!(
        editor.scheduler.background_frame_delay(start),
        Some(FRAME_INTERVAL)
    );
    assert_eq!(
        editor.scheduler.background_frame_delay(
            (start + FRAME_INTERVAL)
                .checked_sub(Duration::from_nanos(1))
                .unwrap()
        ),
        Some(Duration::from_nanos(1))
    );
    assert_eq!(
        editor
            .scheduler
            .background_frame_delay(start + FRAME_INTERVAL),
        Some(Duration::ZERO)
    );
}

#[test]
fn terminal_frame_delay_requires_an_owed_frame() {
    let mut editor = editor();
    let now = crate::time::Instant::now();
    editor.scheduler.last_frame_at = None;
    assert_eq!(editor.scheduler.background_frame_delay(now), None);
    editor.scheduler.background_frame_pending = true;
    assert_eq!(
        editor.scheduler.background_frame_delay(now),
        Some(Duration::ZERO)
    );
}

#[test]
fn pending_terminal_frame_waits_then_renders_without_new_messages() {
    let mut editor = editor();
    editor.scheduler.background_frame_pending = true;
    editor.scheduler.last_frame_at = Some(crate::time::Instant::now() + Duration::from_secs(60));
    editor.tick().unwrap();
    assert_eq!(editor.term.inner.flushes, 0);
    assert!(editor.scheduler.background_frame_pending);
    assert!(editor.term.polls[0] <= FRAME_INTERVAL);

    editor.scheduler.last_frame_at = crate::time::Instant::now().checked_sub(FRAME_INTERVAL);
    editor.tick().unwrap();
    assert_eq!(editor.term.inner.flushes, 1);
    assert!(!editor.scheduler.background_frame_pending);

    // A new output notification immediately after the frame must wait again.
    editor.scheduler.background_frame_pending = true;
    editor.scheduler.last_frame_at = Some(crate::time::Instant::now() + Duration::from_secs(60));
    editor.tick().unwrap();
    assert_eq!(editor.term.inner.flushes, 1);
    assert!(editor.scheduler.background_frame_pending);
}

#[test]
fn filtered_input_does_not_strand_a_due_terminal_frame() {
    let mut editor = editor();
    editor.term.events.push_back(None);
    editor.scheduler.background_frame_pending = true;
    editor.scheduler.last_frame_at = crate::time::Instant::now().checked_sub(FRAME_INTERVAL);
    editor.tick().unwrap();
    assert_eq!(editor.term.inner.flushes, 1);
    assert!(!editor.scheduler.background_frame_pending);
}

#[test]
fn consumed_count_key_does_not_strand_a_due_terminal_frame() {
    let mut editor = editor();
    editor
        .term
        .events
        .extend([Some(InputEvent::Key(Key::char('2'))), None]);
    editor.scheduler.background_frame_pending = true;
    editor.scheduler.last_frame_at = crate::time::Instant::now().checked_sub(FRAME_INTERVAL);
    editor.tick().unwrap();
    assert_eq!(editor.input.count, 2);
    assert_eq!(editor.term.inner.flushes, 1);
    assert!(!editor.scheduler.background_frame_pending);
}

#[test]
fn key_render_does_not_wait_for_terminal_frame_deadline() {
    let mut editor = editor();
    editor
        .term
        .events
        .push_back(Some(InputEvent::Key(Key::char('i'))));
    editor.scheduler.background_frame_pending = true;
    editor.scheduler.last_frame_at = Some(crate::time::Instant::now() + Duration::from_secs(60));
    editor.tick().unwrap();
    assert_eq!(editor.current_mode, Mode::Insert);
    assert_eq!(editor.term.inner.flushes, 1);
    assert!(!editor.scheduler.background_frame_pending);
}

#[test]
fn annotation_actions_do_not_paint_before_the_key_burst_finishes() {
    use crate::annotations::action::Action as AnnotationAction;
    use crate::annotations::kind::Kind;
    use crate::annotations::value::Value;
    use crate::annotations::{Anchor, Annotation, AnnotationOwner};

    let mut editor = editor();
    let id = editor.active_document().annotations.add(
        Annotation::new(
            Kind::new("ui.checkbox"),
            Anchor::point(0),
            AnnotationOwner::User,
        )
        .with_payload(Value::map())
        .with_actions(vec![AnnotationAction::new("toggle").with_default()]),
    );
    editor.keymap.register(
        crate::keymap::KeyContext::Normal,
        Key::char('Q'),
        Action::Editor(EditorAction::ActivateAnnotation),
    );
    editor
        .term
        .events
        .extend([Some(InputEvent::Key(Key::char('Q'))), None]);
    editor.scheduler.background_frame_pending = true;
    editor.scheduler.last_frame_at = Some(crate::time::Instant::now() + Duration::from_secs(60));

    editor.tick().unwrap();

    let checked = editor
        .active_document()
        .annotations
        .get(id)
        .and_then(|annotation| annotation.payload.get("checked").and_then(Value::as_bool));
    assert_eq!(checked, Some(true));

    assert_eq!(editor.term.inner.flushes, 1);
    assert!(!editor.scheduler.background_frame_pending);
}

#[test]
fn completion_results_and_paste_share_the_next_tick_frame() {
    use crate::command_line::commands::completion::{CompletionCandidate, CompletionResult};
    use crate::job_manager::jobs::completion::CompletionPayload;

    let mut editor = editor();
    editor.set_mode(Mode::Command);
    editor.state.command_line = "edit fi".into();
    editor.state.command_line_cursor = editor.state.command_line.len();
    editor.handle_completion_result(CompletionPayload {
        result: CompletionResult::from_candidates(vec![CompletionCandidate {
            text: "file".into(),
            description: String::new(),
            is_directory: false,
        }]),
        input: editor.state.command_line.clone(),
        token_start: 5,
    });
    editor
        .term
        .events
        .push_back(Some(InputEvent::Paste(".txt".into())));
    assert_eq!(editor.term.inner.flushes, 0);

    editor.tick().unwrap();

    assert_eq!(editor.state.command_line, "edit file.txt");
    assert_eq!(editor.term.inner.flushes, 1);
}

#[test]
fn split_and_buffer_replacements_paint_together_on_the_next_tick() {
    use crate::document::manager::Placement;
    use crate::document::ops::ContentKind;
    use crate::split::tree::SplitDirection;

    let mut editor = editor();
    let left = editor.active_document_id();
    let right = crate::document::Document::new(editor.document_manager.next_id()).unwrap();
    let right = editor.open_buffer(right, Placement::Background);
    editor
        .split_window(SplitDirection::Vertical, right)
        .unwrap();
    for (id, text) in [(left, "left replacement"), (right, "right replacement")] {
        editor
            .document_manager
            .get_document_mut(id)
            .unwrap()
            .replace_content(text, ContentKind::Load);
    }
    editor.term.events.push_back(None);
    assert_eq!(editor.term.inner.flushes, 0);

    editor.tick().unwrap();

    assert_eq!(editor.term.inner.flushes, 1);
    let painted = editor.term.inner.get_written_string();
    assert!(painted.contains("left replacement"), "{painted:?}");
    assert!(painted.contains("right replacement"), "{painted:?}");
}

#[cfg(feature = "terminal_emulation")]
#[derive(Debug)]
struct CaptureJobSender(Sender<Sender<JobMessage>>);

#[cfg(feature = "terminal_emulation")]
impl Job for CaptureJobSender {
    fn run(self: Box<Self>, _id: usize, sender: Sender<JobMessage>, _signal: CancellationSignal) {
        self.0.send(sender).unwrap();
    }

    fn is_silent(&self) -> bool {
        true
    }
}

#[cfg(feature = "terminal_emulation")]
#[test]
fn terminal_output_batch_drains_past_ten_without_bypassing_frame_deadline() {
    let mut editor = editor();
    let doc = editor
        .document_manager
        .get_document(editor.active_document_id())
        .unwrap();
    let handle = doc.handle();
    let kind = doc.buffer_kind_id();
    let token = editor
        .job_manager
        .next_token(handle, kind, AsyncOpDomain::Terminal);
    let (tx, rx) = crossbeam_channel::bounded(1);
    let job_id = editor.job_manager.spawn(CaptureJobSender(tx));
    let sender = rx.recv().unwrap();
    let started = editor.job_manager.receiver().recv().unwrap();
    editor.handle_job_message(started);
    editor.update_and_render().unwrap();
    editor.last_notification_generation = editor.state.notifications.generation;
    editor.term.inner.clear();
    editor.scheduler.last_frame_at = Some(crate::time::Instant::now() + Duration::from_secs(60));

    for _ in 0..64 {
        sender
            .send(JobMessage::CustomToken(
                job_id,
                token,
                Box::new(crate::job_manager::jobs::terminal_job::TerminalOutput),
            ))
            .unwrap();
    }
    editor.tick().unwrap();

    assert!(editor.job_manager.receiver().try_recv().is_err());
    assert!(editor.scheduler.background_frame_pending);
    assert_eq!(editor.term.inner.flushes, 0);

    editor.scheduler.last_frame_at = crate::time::Instant::now().checked_sub(FRAME_INTERVAL);
    editor.tick().unwrap();
    assert_eq!(editor.term.inner.flushes, 1);
    assert!(!editor.scheduler.background_frame_pending);
}

#[cfg(feature = "terminal_emulation")]
#[test]
fn hidden_terminal_output_does_not_schedule_a_frame() {
    let mut editor = editor();
    let hidden_id = editor.document_manager.next_id();
    let hidden = crate::document::Document::new(hidden_id).unwrap();
    editor.open_buffer(hidden, crate::document::manager::Placement::Background);
    let doc = editor.document_manager.get_document(hidden_id).unwrap();
    let handle = doc.handle();
    let kind = doc.buffer_kind_id();
    let token = editor
        .job_manager
        .next_token(handle, kind, AsyncOpDomain::Terminal);

    editor.handle_job_message(JobMessage::CustomToken(
        0,
        token,
        Box::new(crate::job_manager::jobs::terminal_job::TerminalOutput),
    ));

    assert!(!editor.scheduler.background_frame_pending);
    assert_eq!(editor.term.inner.flushes, 0);
}

#[cfg(feature = "plugins")]
#[test]
fn poll_timeout_shrinks_to_the_next_plugin_timer() {
    let mut editor = editor();
    assert!(editor
        .plugin_host
        .lua_exec("rift.timer.start(200, function() end)")
        .is_none());

    editor.tick().unwrap();

    assert!(editor.term.polls[0] <= Duration::from_millis(200));
    assert!(editor.term.polls[0] > Duration::from_millis(100));
}

#[cfg(feature = "plugins")]
#[test]
fn poll_timeout_shrinks_to_the_cursor_hold_deadline() {
    let mut editor = editor();

    editor.tick().unwrap();

    assert!(editor.term.polls[0] <= Duration::from_millis(400));
    assert!(editor.term.polls[0] > Duration::from_millis(300));
}

#[test]
fn poll_timeout_shrinks_to_the_search_refresh_deadline() {
    let mut editor = editor();
    editor.state.last_search_query = Some("x".to_string());
    editor.schedule_search_refresh(crate::editor::ops::search::SearchRefresh::Debounced);

    editor.tick().unwrap();

    assert!(editor.term.polls[0] <= super::super::scheduler::SEARCH_REFRESH_DEBOUNCE);
}

#[test]
fn elapsed_search_deadline_refreshes_matches_without_input() {
    use crate::document::ops::{ContentKind, Edit, EditSource};
    let mut editor = editor();
    editor
        .active_document()
        .replace_content("plum", ContentKind::Load);
    editor.search("plum", crate::search::SearchDirection::Forward, false);
    editor.update_and_render().unwrap();
    editor
        .active_document()
        .edit(Edit::insert(0, "plum "), EditSource::User)
        .unwrap();
    editor.update_and_render().unwrap();
    assert_eq!(editor.state.search_matches.len(), 1);

    editor.scheduler.search_refresh = Some(crate::time::Instant::now());
    editor.tick().unwrap();

    let ranges: Vec<_> = editor
        .state
        .search_matches
        .iter()
        .map(|m| m.range.clone())
        .collect();
    assert_eq!(ranges, [0..4, 5..9]);
}

#[test]
fn poll_timeout_shrinks_to_the_syntax_reparse_deadline() {
    let mut editor = editor();
    let doc_id = editor.active_document_id();
    editor
        .scheduler
        .syntax_reparse
        .arm(doc_id, crate::time::Instant::now());

    editor.tick().unwrap();

    assert!(editor.term.polls[0] <= super::super::scheduler::SYNTAX_REPARSE_DEBOUNCE);
}

#[test]
fn poll_timeout_shrinks_to_the_key_sequence_timeout() {
    let mut editor = editor();
    editor.input.keys.push(Key::char('g'));
    editor.scheduler.key_sequence_started_at =
        crate::time::Instant::now().checked_sub(KEY_SEQUENCE_TIMEOUT - Duration::from_millis(50));

    editor.tick().unwrap();

    assert!(editor.term.polls[0] <= Duration::from_millis(50));
}

fn set(editor: &mut Editor<FrameTerminal>, name: &str, value: &str) {
    editor
        .set_option(
            name,
            Some(value),
            crate::command_line::settings::resolver::OptionScope::Global,
        )
        .unwrap();
}

fn screen_row(editor: &mut Editor<FrameTerminal>, row: usize) -> String {
    let cols = editor.render_system.compositor.cols();
    let cells = editor.render_system.compositor.get_composited_slice();
    cells[row * cols..(row + 1) * cols]
        .iter()
        .map(|cell| cell.to_char())
        .collect()
}

#[test]
fn notifications_slide_in_and_out_then_stop_asking_for_frames() {
    let mut editor = editor();
    set(&mut editor, "appearance.notification_duration", "150");
    let row = 22;
    editor.notify(crate::notification::NotificationType::Info, "file written");
    editor.update_and_render().unwrap();
    assert!(!screen_row(&mut editor, row).contains("file written"));
    assert!(editor.scheduler.animation_at.is_some());

    std::thread::sleep(Duration::from_millis(160));
    editor.update_and_render().unwrap();
    assert!(screen_row(&mut editor, row).contains("file written"));
    assert_eq!(editor.scheduler.animation_at, None);

    editor.state.notifications.clear_all();
    editor.update_and_render().unwrap();
    assert!(
        !screen_row(&mut editor, row).contains("file written"),
        "slides out"
    );
    assert!(editor.scheduler.animation_at.is_some());

    std::thread::sleep(Duration::from_millis(160));
    editor.update_and_render().unwrap();
    assert!(!screen_row(&mut editor, row).contains("file"));
    assert_eq!(editor.scheduler.animation_at, None);
}

#[test]
fn notifications_appear_at_once_without_motion() {
    let mut editor = editor();
    editor.notify(crate::notification::NotificationType::Info, "file written");
    editor.update_and_render().unwrap();
    assert!(screen_row(&mut editor, 22).contains("file written"));
    assert_eq!(editor.scheduler.animation_at, None);
}

#[derive(Debug)]
struct WaitForRelease(crossbeam_channel::Receiver<()>);

impl crate::job_manager::Job for WaitForRelease {
    fn run(
        self: Box<Self>,
        _id: usize,
        _sender: crossbeam_channel::Sender<crate::job_manager::JobMessage>,
        _signal: crate::job_manager::CancellationSignal,
    ) {
        let _ = self.0.recv();
    }
}

#[test]
fn slow_jobs_show_progress_until_their_worker_exits() {
    let mut editor = editor();
    let (release, gate) = crossbeam_channel::bounded(1);
    let id = editor.job_manager.spawn(WaitForRelease(gate));
    loop {
        let msg = editor.job_manager.receiver().recv().unwrap();
        let ours =
            matches!(msg, crate::job_manager::JobMessage::Started(started, _) if started == id);
        editor.handle_job_message(msg);
        if ours {
            break;
        }
    }

    editor.update_and_render().unwrap();
    assert!(
        !screen_row(&mut editor, 22).contains("job"),
        "quick jobs never flash"
    );
    assert!(
        editor.scheduler.animation_at.is_some(),
        "asks to show it later"
    );

    std::thread::sleep(Duration::from_millis(320));
    editor.update_and_render().unwrap();
    assert!(screen_row(&mut editor, 22).contains("job"));

    release.send(()).unwrap();
    let deadline = crate::time::Instant::now() + Duration::from_secs(5);
    while editor.job_manager.is_job_live(id) {
        assert!(crate::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    editor.update_and_render().unwrap();
    assert!(
        !screen_row(&mut editor, 22).contains("job"),
        "a silent exit still clears it"
    );
}

#[cfg(feature = "plugins")]
fn lua(editor: &Editor<FrameTerminal>, code: &str) {
    let err = editor.plugin_host.lua_exec(code);
    assert!(err.is_none(), "{err:?}");
}

#[cfg(feature = "plugins")]
fn wait_for_plugin_frame(editor: &mut Editor<FrameTerminal>) {
    let at = editor
        .plugin_frame_at(Instant::now())
        .expect("a frame is requested");
    std::thread::sleep(at.saturating_duration_since(Instant::now()));
    editor.process_background().unwrap();
}

#[cfg(feature = "plugins")]
#[test]
fn plugin_frame_callbacks_run_once_per_frame_after_the_last_paint() {
    let mut editor = editor();
    editor.plugin_host.mark_lua_used();
    editor.update_and_render().unwrap();
    lua(
        &editor,
        "_G.calls = {} _G.before = rift.sys.now() \
         local function step(now, still) \
           table.insert(_G.calls, {now = now, still = still}) \
           if #_G.calls < 3 then rift.anim.frame(step) end \
         end \
         rift.anim.frame(step)",
    );
    let last = editor.scheduler.last_frame_at.unwrap();
    assert_eq!(
        editor.plugin_frame_at(Instant::now()),
        Some(last + FRAME_INTERVAL),
        "callbacks wait for the frame slot"
    );
    assert!(!editor.fire_due_plugin_frames(last), "not before the slot");
    lua(&editor, "assert(#_G.calls == 0)");

    for count in 1..=3 {
        wait_for_plugin_frame(&mut editor);
        lua(&editor, &format!("assert(#_G.calls == {count}, #_G.calls)"));
    }
    lua(
        &editor,
        "for i, call in ipairs(_G.calls) do \
           assert(call.still == false) \
           assert(call.now >= _G.before and (i == 1 or call.now > _G.calls[i - 1].now)) \
         end",
    );
    assert_eq!(
        editor.plugin_frame_at(Instant::now()),
        None,
        "no request left"
    );
}

#[cfg(feature = "plugins")]
#[test]
fn a_plugin_slides_a_float_down_one_row_per_frame() {
    let mut editor = editor();
    editor.plugin_host.mark_lua_used();
    editor.update_and_render().unwrap();
    lua(
        &editor,
        "_G.toast = rift.ui.float({ lines = { 'toast' }, row = 1, col = 0, focus = false }) \
         local function slide() \
           local row = _G.row + 1 \
           _G.row = row \
           _G.toast:update({ row = row }) \
           if row < 4 then rift.anim.frame(slide) end \
         end \
         _G.row = 1 rift.anim.frame(slide)",
    );
    editor.apply_plugin_mutations();
    for row in 2..=4 {
        wait_for_plugin_frame(&mut editor);
        assert!(
            screen_row(&mut editor, row).starts_with("│toast"),
            "frame {row}: {:?}",
            screen_row(&mut editor, row)
        );
        assert!(!screen_row(&mut editor, row - 1).contains("toast"));
    }
    assert_eq!(editor.plugin_frame_at(Instant::now()), None);
}

#[cfg(feature = "plugins")]
#[test]
fn plugin_frames_report_still_during_rapid_input_and_can_be_cancelled() {
    let mut editor = editor();
    editor.plugin_host.mark_lua_used();
    editor.update_and_render().unwrap();
    let now = Instant::now();
    editor.scheduler.input_pace.note(now);
    editor.scheduler.input_pace.note(now);
    lua(
        &editor,
        "_G.still = nil rift.anim.frame(function(_, still) _G.still = still end) \
         _G.cancelled = rift.anim.frame(function() error('cancelled frame ran') end) \
         assert(_G.cancelled:is_valid() and _G.cancelled:cancel()) \
         assert(not _G.cancelled:is_valid() and not _G.cancelled:cancel())",
    );
    wait_for_plugin_frame(&mut editor);
    lua(&editor, "assert(_G.still == true, tostring(_G.still))");
    assert_eq!(editor.plugin_frame_at(Instant::now()), None);
}

#[test]
fn rapid_input_suspends_animation() {
    let mut editor = editor();
    set(&mut editor, "appearance.notification_duration", "150");
    let now = crate::time::Instant::now();
    editor.scheduler.input_pace.note(now);
    editor.scheduler.input_pace.note(now);
    editor.notify(crate::notification::NotificationType::Info, "file written");
    editor.update_and_render().unwrap();
    assert!(screen_row(&mut editor, 22).contains("file written"));

    editor.scheduler.input_pace = crate::motion::InputPace::default();
    editor.update_and_render().unwrap();
    assert!(screen_row(&mut editor, 22).contains("file written"));
    assert_eq!(editor.scheduler.animation_at, None);
}

#[test]
fn poll_timeout_shrinks_to_the_next_notification_expiry() {
    let mut editor = editor();
    editor
        .set_option(
            "editor.poll_rate",
            Some("10000"),
            crate::command_line::settings::resolver::OptionScope::Global,
        )
        .unwrap();
    #[cfg(feature = "plugins")]
    editor.plugin_host.set_cursor_hold_delay_ms(60_000);
    editor.notify(crate::notification::NotificationType::Success, "saved");
    editor.update_and_render().unwrap();
    editor.last_notification_generation = editor.state.notifications.generation;

    editor.tick().unwrap();

    assert!(editor.term.polls[0] <= Duration::from_secs(3));
    assert!(editor.term.polls[0] > Duration::from_secs(2));
}

#[cfg(feature = "plugins")]
fn type_keys_one_tick_each(editor: &mut Editor<FrameTerminal>, keys: &str) -> Vec<usize> {
    keys.chars()
        .map(|key| {
            editor
                .term
                .events
                .push_back(Some(InputEvent::Key(Key::char(key))));
            let before = editor.term.inner.flushes;
            editor.tick().unwrap();
            editor.term.inner.flushes - before
        })
        .collect()
}

#[cfg(feature = "plugins")]
fn tick_with_owed_frames_due(editor: &mut Editor<FrameTerminal>) -> usize {
    let before = editor.term.inner.flushes;
    editor.scheduler.last_frame_at = crate::time::Instant::now().checked_sub(FRAME_INTERVAL);
    editor.tick().unwrap();
    editor.term.inner.flushes - before
}

#[cfg(feature = "plugins")]
#[test]
fn text_changed_handler_that_changes_nothing_adds_no_frame_after_the_key() {
    let mut editor = editor();
    editor.plugin_host.mark_lua_used();
    assert!(editor
        .plugin_host
        .lua_exec(
            "_G.calls = 0 rift.event.on('TextChanged', function() _G.calls = _G.calls + 1 end)"
        )
        .is_none());

    assert_eq!(type_keys_one_tick_each(&mut editor, "iabc"), [1, 1, 1, 1]);
    assert_eq!(tick_with_owed_frames_due(&mut editor), 0);
    assert!(!editor.scheduler.background_frame_pending);

    editor.update_lua_state();
    assert!(editor
        .plugin_host
        .lua_exec("assert(_G.calls == 3, _G.calls)")
        .is_none());
}

#[cfg(feature = "plugins")]
#[test]
fn text_changed_annotation_is_painted_in_the_frame_of_the_key() {
    let mut editor = editor();
    editor.plugin_host.mark_lua_used();
    assert!(editor
        .plugin_host
        .lua_exec(
            "rift.event.on('TextChanged', function(ev)
               ev.buf:set_annotations('probe', {
                 { kind = 'probe.mark', pos = { row = 1, col = 0 },
                   adornment = { text = 'MARK' .. ev.buf:line(1), placement = 'trailing' } },
               })
             end)",
        )
        .is_none());
    assert_eq!(type_keys_one_tick_each(&mut editor, "i"), [1]);
    editor.term.inner.clear();

    assert_eq!(type_keys_one_tick_each(&mut editor, "q"), [1]);
    assert!(editor.term.inner.get_written_string().contains("MARKq"));
    assert_eq!(type_keys_one_tick_each(&mut editor, "z"), [1]);
    assert!(editor.term.inner.get_written_string().contains("MARKqz"));
    assert_eq!(tick_with_owed_frames_due(&mut editor), 0);
}
