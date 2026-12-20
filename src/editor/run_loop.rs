use super::scheduler::FrameRequest;
use super::{pending_grammar, text_object_input, Editor};
use crate::action::{Action, EditorAction};
use crate::command::Command;
use crate::error::{ErrorType, RiftError};
use crate::key::{InputEvent, Key};
use crate::mode::Mode;
use crate::term::TerminalBackend;
use crate::time::Instant;
use std::time::Duration;

const INPUT_BATCH: usize = 32;
const BATCH_BUDGET: Duration = Duration::from_millis(2);

impl<T: TerminalBackend> Editor<T> {
    /// # Errors
    ///
    /// Returns an error if the initial render or a tick fails.
    pub fn run(&mut self) -> Result<(), RiftError> {
        self.term.start_input()?;
        self.update_and_render()?;

        // Main event loop
        while !self.should_quit() {
            self.tick()?;
        }

        #[cfg(feature = "plugins")]
        self.raise(crate::plugin::events::EventPayload::EditorQuit);

        Ok(())
    }

    /// # Errors
    ///
    /// Returns an error if a tick's input, job, or render work fails.
    pub(crate) fn tick(&mut self) -> Result<(), RiftError> {
        let result = self.tick_inner();
        #[cfg(debug_assertions)]
        {
            let violations = self.assert_invariants(crate::invariants::InvariantTier::Fast);
            crate::invariants::log_violations(&violations);
        }
        result
    }

    fn tick_inner(&mut self) -> Result<(), RiftError> {
        // Pending-key timer only applies while a sequence is in progress.
        if self.input.keys.is_empty() {
            self.scheduler.key_sequence_started_at = None;
        }

        self.drain_syntax_sync();
        self.poll_pending_syntax_reparse();
        self.poll_git_gutter_diff();
        let ready = self.wait_for_work()?;
        self.flush_pending_keys_on_timeout();
        self.process_input(ready)?;

        if self.immediate_frame() {
            self.update_and_render()?;
        }
        if !self.exit_requested() {
            self.process_background()?;
        }
        self.detach_if_quitting();

        Ok(())
    }

    fn immediate_frame(&self) -> bool {
        self.scheduler.frame_request != FrameRequest::None
            || (!self.scheduler.background_frame_pending && self.visible_buffer_replaced())
    }

    fn wait_for_work(&mut self) -> Result<bool, RiftError> {
        let now = Instant::now();
        let immediate = self.immediate_frame()
            || (!self.scheduler.deferred_keys.is_empty() && !self.is_git_status_refreshing())
            || self.state.notifications.generation != self.last_notification_generation
            || self.exit_requested();
        #[cfg(feature = "plugins")]
        let immediate = immediate
            || (!self.frame_events.is_empty() && !self.scheduler.background_frame_pending);
        #[cfg(feature = "lsp")]
        let immediate = immediate || self.lsp_manager.has_pending_logs();

        let deadline = if immediate {
            Some(now)
        } else {
            self.next_deadline(now)
        };
        let timeout = deadline.map(|deadline| deadline.saturating_duration_since(now));
        if timeout == Some(Duration::ZERO) || !self.job_manager.receiver().is_empty() {
            return self.term.poll(Duration::ZERO);
        }
        let mut wait = crossbeam_channel::Select::new();
        let duration = if self.term.register_input(&mut wait) {
            wait.recv(self.job_manager.receiver());
            #[cfg(feature = "lsp")]
            self.lsp_manager.register_wait(&mut wait);
            if let (Some(deadline), Some(timeout)) = (deadline, timeout) {
                if wait.try_ready().is_err() {
                    #[cfg(windows)]
                    let _resolution = crate::time::windows::TimerResolution::for_wait(timeout);
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if self.is_frame_deadline(deadline, now) {
                        if wait
                            .ready_timeout(crate::time::coarse_wait(remaining))
                            .is_err()
                        {
                            while Instant::now() < deadline && wait.try_ready().is_err() {
                                std::thread::yield_now();
                            }
                        }
                    } else {
                        let _ = wait.ready_timeout(remaining);
                    }
                }
            } else {
                wait.ready();
            }
            Duration::ZERO
        } else {
            let limit = Duration::from_millis(self.state.settings.poll_timeout_ms());
            timeout.map_or(limit, |delay| delay.min(limit))
        };
        drop(wait);
        self.term.poll(duration).map_err(|e| {
            RiftError::new(
                ErrorType::Internal,
                crate::constants::errors::POLL_FAILED,
                e.to_string(),
            )
        })
    }

    #[cfg_attr(not(feature = "plugins"), allow(unused_variables))]
    fn is_frame_deadline(&self, deadline: Instant, now: Instant) -> bool {
        #[cfg(feature = "plugins")]
        if self.plugin_frame_at(now) == Some(deadline) {
            return true;
        }
        self.scheduler.animation_at == Some(deadline)
    }

    fn process_input(&mut self, mut ready: bool) -> Result<(), RiftError> {
        let start = Instant::now();
        for index in 0..INPUT_BATCH {
            if self.exit_requested() || (index != 0 && start.elapsed() >= BATCH_BUDGET) {
                break;
            }
            if self.input.keys.is_empty() {
                self.scheduler.key_sequence_started_at = None;
            }
            if !self.scheduler.deferred_keys.is_empty() && !self.is_git_status_refreshing() {
                if let Some(key) = self.scheduler.deferred_keys.pop_front() {
                    self.handle_key_press(key);
                }
                continue;
            }
            if !ready && (index == 0 || !self.term.poll(Duration::ZERO)?) {
                break;
            }
            ready = false;
            if let Some(event) = self.term.read_event()? {
                self.handle_input_event(event);
            }
        }
        Ok(())
    }

    fn process_background(&mut self) -> Result<(), RiftError> {
        self.drain_job_messages();
        #[cfg(feature = "lsp")]
        self.poll_lsp();
        #[cfg(feature = "plugins")]
        {
            let now = Instant::now();
            self.expire_held_saves(now);
            self.fire_due_plugin_timers(now);
        }

        let now = Instant::now();
        #[cfg(feature = "plugins")]
        let plugin_frame = self.fire_due_plugin_frames(now);
        #[cfg(not(feature = "plugins"))]
        let plugin_frame = false;
        if self.state.notifications.generation != self.last_notification_generation {
            self.last_notification_generation = self.state.notifications.generation;
            self.refresh_messages_buffer_if_open();
        }
        let registers_revision = self.registers_revision();
        if self.registers.listed_revision != registers_revision {
            self.registers.listed_revision = registers_revision;
            self.refresh_registers_buffer_if_open();
        }
        #[cfg(feature = "plugins")]
        if !self.frame_events.is_empty() && !self.scheduler.background_frame_pending {
            self.dispatch_frame_events();
        }
        if self.state.notifications.overlay_changed() || self.visible_buffer_replaced() {
            self.scheduler.background_frame_pending = true;
        }
        if self.scheduler.frame_request == FrameRequest::Paint {
            self.scheduler.background_frame_pending = true;
            self.scheduler.frame_request = FrameRequest::None;
        }
        if self.scheduler.frame_request == FrameRequest::Full
            || self.scheduler.background_frame_delay(now) == Some(Duration::ZERO)
            || self.scheduler.search_refresh.is_some_and(|at| at <= now)
            || self
                .state
                .notifications
                .next_expiry()
                .is_some_and(|at| at <= now)
            || self.scheduler.animation_at.is_some_and(|at| at <= now)
            || plugin_frame
        {
            self.update_and_render()?;
        }
        Ok(())
    }

    #[cfg(feature = "plugins")]
    fn plugin_frame_at(&self, now: Instant) -> Option<Instant> {
        self.plugin_host.wants_frame().then(|| {
            self.scheduler
                .last_frame_at
                .map_or(now, |last| last + crate::time::FRAME_INTERVAL)
        })
    }

    #[cfg(feature = "plugins")]
    fn fire_due_plugin_frames(&mut self, now: Instant) -> bool {
        if self.plugin_frame_at(now).is_none_or(|at| at > now) {
            return false;
        }
        let still = self.scheduler.input_pace.rapid_until(now).is_some();
        self.call_plugins(|editor| editor.plugin_host.fire_frames(now, still));
        true
    }

    fn next_deadline(&self, now: crate::time::Instant) -> Option<crate::time::Instant> {
        let deadlines = [
            self.scheduler.next_deadline(self.active_document_id(), now),
            self.state.notifications.next_expiry(),
        ]
        .into_iter()
        .flatten();
        #[cfg(feature = "plugins")]
        let deadlines = deadlines
            .chain(self.plugin_host.next_timer_deadline())
            .chain(self.plugin_frame_at(now));
        #[cfg(feature = "lsp")]
        let deadlines = deadlines.chain(self.lsp_manager.next_deadline());
        deadlines.min()
    }

    #[cfg(feature = "plugins")]
    pub(super) fn fire_due_plugin_timers(&mut self, now: crate::time::Instant) -> bool {
        if self
            .plugin_host
            .next_timer_deadline()
            .is_none_or(|deadline| deadline > now)
        {
            return false;
        }
        if let Some((buf, row, col)) = self.plugin_host.take_due_cursor_hold(now) {
            let win = self.split_tree.focused_window_id().get();
            self.raise(crate::plugin::events::EventPayload::CursorHold {
                buf,
                win,
                row,
                col,
                now,
            });
            true
        } else {
            self.call_plugins(|editor| editor.plugin_host.fire_due_lua_timers(now))
        }
    }

    fn drain_job_messages(&mut self) {
        let started = Instant::now();
        for _ in 0..256 {
            let Ok(msg) = self.job_manager.receiver().try_recv() else {
                break;
            };
            self.handle_job_message(msg);
            if started.elapsed() >= BATCH_BUDGET {
                break;
            }
        }
    }

    #[cfg(feature = "lsp")]
    fn poll_lsp(&mut self) {
        self.lsp_flush_pending_changes();
        for msg in self.lsp_manager.poll() {
            let visible = match &msg {
                crate::lsp::LspMessage::Log { .. } => false,
                #[cfg(feature = "plugins")]
                crate::lsp::LspMessage::PluginResponse { .. }
                | crate::lsp::LspMessage::ServerNotification { .. } => false,
                _ => true,
            };
            self.scheduler.background_frame_pending |= visible;
            msg.apply(self);
        }
    }

    fn handle_input_event(&mut self, event: InputEvent) {
        if matches!(event, InputEvent::Key(_) | InputEvent::Paste(_)) {
            self.scheduler.input_pace.note(Instant::now());
        }
        match event {
            InputEvent::Paste(text) => self.handle_paste(&text),
            InputEvent::Resize(cols, rows) => self.handle_terminal_resize(rows, cols),
            InputEvent::Focus(gained) => {
                #[cfg(feature = "plugins")]
                self.raise(if gained {
                    crate::plugin::events::EventPayload::FocusGained
                } else {
                    crate::plugin::events::EventPayload::FocusLost
                });
                #[cfg(not(feature = "plugins"))]
                let _ = gained;
            }
            InputEvent::Key(key) => {
                if self.is_git_status_refreshing() {
                    self.scheduler.deferred_keys.push_back(key);
                } else {
                    self.handle_key_press(key);
                }
            }
        }
    }

    fn handle_terminal_resize(&mut self, rows: u16, cols: u16) {
        self.render_system.resize(rows as usize, cols as usize);
        self.request_full_redraw();
        #[cfg(feature = "plugins")]
        self.raise(crate::plugin::events::EventPayload::WindowResized { rows, cols });
    }

    pub(super) fn handle_key_press(&mut self, key_press: Key) {
        self.state.update_keypress(key_press);
        #[cfg(feature = "plugins")]
        if self.handle_plugin_ui_key(key_press) {
            self.finish_key(key_press);
            return;
        }
        #[cfg(any(feature = "plugins", feature = "lsp"))]
        if self.capture_popup_key(key_press) {
            self.finish_key(key_press);
            return;
        }
        if self.handle_terminal_insert_key(key_press) {
            return;
        }
        if !(self.cancel_operator_on_escape(key_press)
            || self.feed_pending_grammar(key_press)
            || self.start_text_object_grammar(key_press)
            || self.feed_surround_line(key_press)
            || self.accumulate_count_digit(key_press))
        {
            self.dispatch_pending_keys(key_press);
        }
        self.release_spent_register();
        self.finish_key(key_press);
    }

    fn release_spent_register(&mut self) {
        if std::mem::take(&mut self.input.register_fresh) {
            return;
        }
        let idle = self.current_mode != Mode::OperatorPending
            && self.input.grammar.is_none()
            && self.input.keys.is_empty()
            && self.input.count == 0;
        if idle {
            self.input.register = None;
            self.input.count_before_register = 0;
        }
    }

    #[cfg(any(feature = "plugins", feature = "lsp"))]
    fn capture_popup_key(&mut self, key_press: Key) -> bool {
        #[cfg(feature = "plugins")]
        if self.plugin_ui_owns_popup() {
            return false;
        }
        #[cfg(feature = "plugins")]
        if !self.popup.is_open() {
            return self.capture_plugin_float_key(key_press);
        }
        if !self.popup.is_open() {
            return false;
        }
        if key_press.is(Key::ESC) {
            self.popup.close();
            return true;
        }
        let Some(delta) = popup_scroll(key_press) else {
            return false;
        };
        self.popup.scroll(delta);
        true
    }

    #[cfg(feature = "plugins")]
    fn capture_plugin_float_key(&mut self, key_press: Key) -> bool {
        let Some(id) = self.plugin_floats.focused() else {
            return false;
        };
        if key_press.is(Key::ESC) {
            self.plugin_floats.close(id);
            self.plugin_host.forget_float(id);
            self.request_frame();
            return true;
        }
        let Some(delta) = popup_scroll(key_press) else {
            return false;
        };
        self.plugin_floats.scroll(id, delta);
        self.request_frame();
        true
    }

    fn cancel_operator_on_escape(&mut self, key_press: Key) -> bool {
        if key_press.is(Key::ESC) && self.current_mode == Mode::OperatorPending {
            self.set_mode(Mode::Normal);
            self.input.keys.clear();
            self.input.count = 0;
            self.input.grammar = None;
            return true;
        }
        false
    }

    fn handle_terminal_insert_key(&mut self, key_press: Key) -> bool {
        if self.current_mode != Mode::Insert
            || !self.active_doc_is(crate::document::Document::is_terminal)
        {
            return false;
        }
        let terminal_match = self.lookup_key_sequence(
            crate::keymap::KeyContext::Terminal,
            std::slice::from_ref(&key_press),
        );
        if let crate::keymap::trie::MatchResult::Exact(action)
        | crate::keymap::trie::MatchResult::Ambiguous(action) = terminal_match
        {
            let action = action.clone();
            self.handle_action(&action);
            self.finish_key(key_press);
        } else if let Some(term) = self.active_document().terminal_mut() {
            let bytes = key_press.to_vt100_bytes();
            if !bytes.is_empty() {
                term.scroll_to_bottom();
                term.write(&bytes);
            }
        }
        true
    }

    fn feed_pending_grammar(&mut self, key_press: Key) -> bool {
        let Some(grammar) = self.input.grammar.take() else {
            return false;
        };
        self.advance_pending_grammar(grammar, key_press);
        self.clamp_normal_cursor();
        true
    }

    fn start_text_object_grammar(&mut self, key_press: Key) -> bool {
        if self.current_mode != Mode::OperatorPending || !self.input.keys.is_empty() {
            return false;
        }
        let Some(modifier) = key_press
            .text()
            .and_then(crate::text_objects::modifier_for_key)
        else {
            return false;
        };
        self.input.grammar = Some(pending_grammar::PendingGrammar::TextObject(
            text_object_input::PendingTextObject::new(modifier),
        ));
        true
    }

    fn feed_surround_line(&mut self, key_press: Key) -> bool {
        let is_surround_add = matches!(
            self.input.operator,
            Some(super::pending_grammar::PendingOperator::SurroundAdd(_))
        );
        let is_second_g = self.current_mode == Mode::OperatorPending
            && self.input.keys.is_empty()
            && key_press.is(Key::char('g'));
        if !is_surround_add || !is_second_g {
            return false;
        }
        self.handle_action(&Action::Editor(EditorAction::SurroundGiveLine));
        true
    }

    fn accumulate_count_digit(&mut self, key_press: Key) -> bool {
        let Some(ch) = key_press.text() else {
            return false;
        };
        if !ch.is_ascii_digit() || (ch == '0' && self.input.count == 0) {
            return false;
        }
        if !self.input.keys.is_empty()
            || matches!(
                self.current_mode,
                Mode::Insert | Mode::Replace | Mode::Command | Mode::Search | Mode::Rename
            )
        {
            return false;
        }
        let digit = ch.to_digit(10).unwrap() as usize;
        if self.current_mode == Mode::OperatorPending && self.input.operator_count == 0 {
            self.input.operator_count = self.input.count.max(1);
            self.input.count = digit;
        } else {
            self.input.count = self.input.count.saturating_mul(10).saturating_add(digit);
        }
        true
    }

    fn dispatch_pending_keys(&mut self, key_press: Key) {
        use crate::keymap::trie::MatchResult;

        let before_register = std::mem::take(&mut self.input.count_before_register);
        if before_register > 0 {
            self.input.count = before_register.saturating_mul(self.input.count.max(1));
        }
        self.input.keys.push(key_press);
        loop {
            let context = self.resolve_key_context();
            match self.lookup_key_sequence(context, &self.input.keys) {
                MatchResult::Exact(action) => {
                    let action = action.clone();
                    self.input.keys.clear();
                    self.handle_action(&action);
                    if self.current_mode != Mode::OperatorPending
                        && !matches!(
                            self.input.grammar,
                            Some(pending_grammar::PendingGrammar::ReplaceChar)
                        )
                    {
                        self.input.count = 0;
                    }
                }
                MatchResult::Ambiguous(action @ Action::Editor(EditorAction::Operator(_))) => {
                    let action = action.clone();
                    self.input.keys.clear();
                    self.scheduler.key_sequence_started_at = None;
                    self.handle_action(&action);
                }
                MatchResult::Ambiguous(_) | MatchResult::Prefix => {
                    self.scheduler
                        .key_sequence_started_at
                        .get_or_insert_with(Instant::now);
                }
                MatchResult::None => {
                    if self.input.keys.len() > 1 {
                        if self.retry_without_last_key(context) {
                            continue;
                        }
                    } else {
                        self.handle_single_unmatched_key();
                    }
                }
            }
            break;
        }
    }

    /// Returns `true` when the loop should re-dispatch without the last key.
    fn retry_without_last_key(&mut self, context: crate::keymap::KeyContext) -> bool {
        use crate::keymap::trie::MatchResult;

        let last = self.input.keys.pop().unwrap();
        match self.lookup_key_sequence(context, &self.input.keys) {
            MatchResult::Ambiguous(action) | MatchResult::Exact(action) => {
                let action = action.clone();
                self.input.keys.clear();
                let mode_before = self.current_mode;
                self.handle_action(&action);
                self.input.count = 0;

                self.input.keys.push(last);
                if self.current_mode == mode_before {
                    // Mode unchanged: normal re-dispatch.
                    return true;
                }
                match self.lookup_key_sequence(context, &[last]) {
                    MatchResult::Exact(a) | MatchResult::Ambiguous(a) => {
                        let a = a.clone();
                        self.input.keys.clear();
                        self.handle_action(&a);
                        self.input.count = 0;
                        false
                    }
                    _ => true,
                }
            }
            _ => {
                self.input.keys.clear();
                self.input.keys.push(last);
                true
            }
        }
    }

    fn handle_single_unmatched_key(&mut self) {
        if matches!(self.current_mode, Mode::Insert | Mode::Replace) {
            let k = self.input.keys[0];
            self.input.keys.clear();
            if let Some(ch) = k.text() {
                self.handle_action(&Action::Editor(EditorAction::InsertChar(ch)));
            }
            // Else ignore?
        } else if self.current_mode == Mode::Command
            || self.current_mode == Mode::Search
            || self.current_mode == Mode::Rename
        {
            let k = self.input.keys[0];
            self.input.keys.clear();
            if k == Key::SHIFT_TAB {
                self.handle_mode_management(Command::TabCompletePrev);
            } else if k.is(Key::TAB) {
                self.handle_mode_management(Command::TabComplete);
            } else if let Some(ch) = k.text() {
                self.handle_action(&Action::Editor(EditorAction::InsertChar(ch)));
            }
        } else {
            self.input.keys.clear();
            // Unrecognized key cancels any pending operator.
            if self.current_mode == Mode::OperatorPending {
                self.set_mode(Mode::Normal);
                self.input.count = 0;
            }
        }
    }

    fn resolve_key_context(&self) -> crate::keymap::KeyContext {
        use crate::keymap::KeyContext;

        match self.current_mode {
            Mode::Normal => {
                if self.active_doc_is(super::super::document::Document::is_terminal) {
                    KeyContext::TerminalNormal
                } else if let Some(doc) = self
                    .document_manager
                    .get_document(self.active_document_id())
                {
                    KeyContext::Buffer(doc.buffer_kind_id())
                } else {
                    KeyContext::Normal
                }
            }
            Mode::Visual | Mode::VisualLine | Mode::VisualBlock => KeyContext::Visual,
            Mode::OperatorPending => KeyContext::OperatorPending,
            Mode::Insert | Mode::Replace => KeyContext::Insert,
            Mode::Command | Mode::Rename => KeyContext::Command,
            Mode::Search => KeyContext::Search,
        }
    }

    fn resolve_parent_key_context(
        &self,
        context: crate::keymap::KeyContext,
    ) -> Option<crate::keymap::KeyContext> {
        match context {
            crate::keymap::KeyContext::Buffer(id) => {
                if let Some(doc) = self
                    .document_manager
                    .get_document(self.active_document_id())
                {
                    if doc.buffer_kind_id() == id {
                        return match doc.key_fallback() {
                            crate::document::runtime::KeyFallback::Normal => {
                                Some(crate::keymap::KeyContext::Normal)
                            }
                            #[cfg(feature = "plugins")]
                            crate::document::runtime::KeyFallback::Global => {
                                Some(crate::keymap::KeyContext::Global)
                            }
                            crate::document::runtime::KeyFallback::None => None,
                        };
                    }
                }
                if let Some(desc) = self.buffer_kinds.get_by_id(id) {
                    return match desc.policies.key_fallback {
                        crate::document::runtime::KeyFallback::Normal => {
                            Some(crate::keymap::KeyContext::Normal)
                        }
                        #[cfg(feature = "plugins")]
                        crate::document::runtime::KeyFallback::Global => {
                            Some(crate::keymap::KeyContext::Global)
                        }
                        crate::document::runtime::KeyFallback::None => None,
                    };
                }
                if id == crate::document::runtime::BufferKindId::TERMINAL {
                    None
                } else {
                    Some(crate::keymap::KeyContext::Normal)
                }
            }
            other => crate::keymap::KeyMap::parent_context(other),
        }
    }

    /// Look up a key sequence in the keymap using the active editor parent resolver.
    fn lookup_key_sequence<'a>(
        &'a self,
        context: crate::keymap::KeyContext,
        keys: &[crate::key::Key],
    ) -> crate::keymap::trie::MatchResult<'a> {
        #[cfg(feature = "plugins")]
        if let Some(map) = self.buffer_keymaps.get(&self.active_document_id()) {
            let local =
                map.lookup_with_parent(context, keys, |ctx| self.resolve_parent_key_context(ctx));
            if local != crate::keymap::trie::MatchResult::None {
                return local;
            }
        }
        self.keymap
            .lookup_with_parent(context, keys, |ctx| self.resolve_parent_key_context(ctx))
    }

    pub(super) fn handle_paste(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        #[cfg(feature = "plugins")]
        if self.wants_event("Paste")
            && !matches!(
                self.raise(crate::plugin::events::EventPayload::Paste {
                    text: text.as_bytes().to_vec(),
                }),
                crate::plugin::events::SaveDecision::Proceed
            )
        {
            return;
        }

        let is_terminal_insert = self.current_mode == Mode::Insert
            && self.active_doc_is(super::super::document::Document::is_terminal);
        if is_terminal_insert {
            if let Some(doc) = self
                .document_manager
                .get_document_mut(self.active_document_id())
            {
                if let Some(term) = doc.terminal_mut() {
                    term.scroll_to_bottom();
                    term.write(text.as_bytes());
                }
            }
            self.request_frame();
            return;
        }

        let text = crate::clipboard::normalize_newlines(text);
        let text = text.as_ref();

        match self.current_mode {
            Mode::Insert => {
                let clip = crate::clipboard::Clip::from_plain(
                    text.chars()
                        .map(crate::character::Character::from)
                        .collect(),
                );
                self.put_into_active(&clip, crate::document::ops::PutAt::Paste);
            }
            Mode::Replace => {
                self.replace_paste(text);
            }
            Mode::Command | Mode::Search | Mode::Rename => {
                for ch in text.chars() {
                    self.handle_mode_management(Command::AppendToCommandLine(ch));
                }
            }
            _ => {
                let clip = crate::clipboard::Clip::from_plain(
                    text.chars()
                        .map(crate::character::Character::from)
                        .collect(),
                );
                self.put_into_active(&clip, crate::document::ops::PutAt::Cursor { before: false });
                self.clamp_normal_cursor();
            }
        }

        self.request_frame();
    }

    pub(super) fn flush_pending_keys_on_timeout(&mut self) {
        use crate::keymap::trie::MatchResult;

        if !self
            .scheduler
            .key_sequence_expired(crate::time::Instant::now())
        {
            return;
        }

        let context = self.resolve_key_context();
        let action = match self.lookup_key_sequence(context, &self.input.keys) {
            MatchResult::Exact(action) | MatchResult::Ambiguous(action) => Some(action.clone()),
            _ => None,
        };
        self.input.keys.clear();
        self.scheduler.key_sequence_started_at = None;

        if let Some(action) = action {
            self.handle_action(&action);
            self.input.count = 0;
            self.request_frame();
        }
    }
}

#[cfg(any(feature = "plugins", feature = "lsp"))]
fn popup_scroll(key: Key) -> Option<isize> {
    if key.is(Key::char('j')) || key.is(Key::DOWN) {
        Some(1)
    } else if key.is(Key::char('k')) || key.is(Key::UP) {
        Some(-1)
    } else if key.is(Key::PAGE_DOWN) {
        Some(10)
    } else if key.is(Key::PAGE_UP) {
        Some(-10)
    } else {
        None
    }
}

#[cfg(test)]
#[path = "terminal_frame_tests.rs"]
mod terminal_frame_tests;
