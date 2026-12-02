use super::scheduler::FrameRequest;
use super::{pending_grammar, text_object_input, Editor};
use crate::action::{Action, EditorAction};
use crate::command::Command;
use crate::error::{ErrorType, RiftError};
use crate::key::{InputEvent, Key};
use crate::mode::Mode;
use crate::term::TerminalBackend;

impl<T: TerminalBackend> Editor<T> {
    /// # Errors
    ///
    /// Returns an error if the initial render or a tick fails.
    pub fn run(&mut self) -> Result<(), RiftError> {
        // Initial render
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
        self.drain_job_messages();
        self.replay_deferred_keys()?;
        self.drain_syntax_sync();
        self.poll_pending_syntax_reparse();
        self.poll_git_gutter_diff();

        // Poll LSP messages, after pushing every unsent edit so the server
        // answers against the buffer the user actually sees.
        #[cfg(feature = "lsp")]
        {
            self.poll_lsp();
        }

        let current_gen = self.state.notifications.generation;
        let notif_changed = current_gen != self.last_notification_generation;
        if notif_changed {
            self.refresh_messages_buffer_if_open();
        }

        // Poll for input
        let now = crate::time::Instant::now();
        let mut timeout = std::time::Duration::from_millis(self.state.settings.poll_timeout_ms());
        if let Some(deadline) = self.next_deadline(now) {
            timeout = timeout.min(deadline.saturating_duration_since(now));
        }
        if self.scheduler.frame_request != FrameRequest::None || self.unrendered_key_count != 0 {
            timeout = std::time::Duration::ZERO;
        }
        #[cfg(feature = "plugins")]
        if !self.frame_events.is_empty() {
            timeout = std::time::Duration::ZERO;
        }
        let input_ready = self.term.poll(timeout).map_err(|e| {
            RiftError::new(
                ErrorType::Internal,
                crate::constants::errors::POLL_FAILED,
                e.to_string(),
            )
        })?;

        // Output can arrive while polling; apply it before either kind of frame.
        self.drain_job_messages();
        #[cfg(feature = "plugins")]
        let timers_fired = {
            let now = crate::time::Instant::now();
            let resumed = self.expire_held_saves(now);
            self.fire_due_plugin_timers(now) || resumed
        };
        if input_ready {
            self.handle_input_event()?;
        } else {
            self.flush_pending_keys_on_timeout();
        }

        let now = crate::time::Instant::now();
        let idle_frame = !input_ready
            && (notif_changed
                || self.state.notifications.tick(timeout)
                || self.render_system.needs_animation_frame());
        #[cfg(feature = "plugins")]
        let idle_frame =
            idle_frame || (!input_ready && (timers_fired || !self.frame_events.is_empty()));
        let action_frame = if self.unrendered_key_count == 0 {
            self.scheduler.frame_request == FrameRequest::Paint || self.visible_buffer_replaced()
        } else {
            !input_ready
        };
        if self.scheduler.frame_request == FrameRequest::Full
            || action_frame
            || idle_frame
            || self
                .scheduler
                .search_refresh
                .is_some_and(|deadline| deadline <= now)
            || self.scheduler.terminal_frame_delay(now) == Some(std::time::Duration::ZERO)
        {
            self.update_and_render()?;
            self.state.notifications.mark_rendered();
        }

        if notif_changed {
            self.last_notification_generation = current_gen;
        }

        self.detach_if_quitting();

        Ok(())
    }

    fn next_deadline(&self, now: crate::time::Instant) -> Option<crate::time::Instant> {
        let deadlines = [
            self.scheduler.next_deadline(self.active_document_id(), now),
            self.state.notifications.next_expiry(),
        ]
        .into_iter()
        .flatten();
        #[cfg(feature = "plugins")]
        let deadlines = deadlines.chain(self.plugin_host.next_timer_deadline());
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
        const MAX_NONTERMINAL_MESSAGES: usize = 10;
        const JOB_DRAIN_BUDGET: std::time::Duration = std::time::Duration::from_millis(2);
        const BUDGET_CHECK_INTERVAL: usize = 256;
        for doc in self.document_manager.documents_iter() {
            self.job_manager
                .register_document_handle(doc.handle(), doc.buffer_kind_id());
        }
        let started = crate::time::Instant::now();
        let mut processed_jobs = 0;
        let mut nonterminal_jobs = 0;
        while let Ok(msg) = self.job_manager.receiver().try_recv() {
            let terminal_output = matches!(
                &msg,
                crate::job_manager::JobMessage::CustomToken(_, _, payload) if payload.is_terminal_output()
            );
            if !terminal_output {
                self.request_frame();
                nonterminal_jobs += 1;
            }
            self.handle_job_message(msg);
            processed_jobs += 1;
            // Wakeups are cheap and coalesce into one snapshot. Bound sustained
            // producers without imposing the old ten-message limit on output.
            if nonterminal_jobs >= MAX_NONTERMINAL_MESSAGES
                || (processed_jobs % BUDGET_CHECK_INTERVAL == 0
                    && started.elapsed() >= JOB_DRAIN_BUDGET)
            {
                break;
            }
        }
    }

    #[cfg(feature = "lsp")]
    fn poll_lsp(&mut self) {
        self.lsp_flush_pending_changes();
        let lsp_msgs = self.lsp_manager.poll();
        if !lsp_msgs.is_empty() {
            self.request_frame();
        }
        for msg in lsp_msgs {
            msg.apply(self);
        }
    }

    /// Returns `true` when the input was fully handled by an early exit.
    fn handle_input_event(&mut self) -> Result<bool, RiftError> {
        let Some(event) = self.term.read_event()? else {
            // A filtered event (e.g. Windows key-release) never
            // reaches the coalescing check; flush any owed render.
            self.flush_coalesced_render_if_idle()?;
            return Ok(true);
        };

        let key_press = match event {
            InputEvent::Paste(text) => {
                self.handle_paste(&text);
                self.flush_coalesced_render_if_idle()?;
                return Ok(true);
            }
            InputEvent::Resize(cols, rows) => {
                self.handle_terminal_resize(rows, cols);
                return Ok(true);
            }
            InputEvent::Focus(gained) => {
                #[cfg(feature = "plugins")]
                self.raise(if gained {
                    crate::plugin::events::EventPayload::FocusGained
                } else {
                    crate::plugin::events::EventPayload::FocusLost
                });
                #[cfg(not(feature = "plugins"))]
                let _ = gained;
                return Ok(true);
            }
            InputEvent::Key(key) => key,
        };
        if self.is_git_status_refreshing() || !self.scheduler.deferred_keys.is_empty() {
            self.scheduler.deferred_keys.push_back(key_press);
            self.flush_coalesced_render_if_idle()?;
            return Ok(true);
        }

        self.handle_key_press(key_press)
    }

    fn handle_terminal_resize(&mut self, rows: u16, cols: u16) {
        self.render_system.resize(rows as usize, cols as usize);
        self.request_full_redraw();
        #[cfg(feature = "plugins")]
        self.raise(crate::plugin::events::EventPayload::WindowResized { rows, cols });
    }

    fn replay_deferred_keys(&mut self) -> Result<(), RiftError> {
        while !self.is_git_status_refreshing() {
            let Some(key) = self.scheduler.deferred_keys.pop_front() else {
                return Ok(());
            };
            self.handle_key_press(key)?;
        }

        Ok(())
    }

    pub(super) fn handle_key_press(&mut self, key_press: Key) -> Result<bool, RiftError> {
        // Update debug info
        self.state.update_keypress(key_press);

        #[cfg(feature = "plugins")]
        if self.handle_plugin_ui_key(key_press)? {
            return Ok(true);
        }

        #[cfg(any(feature = "plugins", feature = "lsp"))]
        if self.capture_popup_key(key_press)? {
            return Ok(true);
        }
        let consumed = self.cancel_operator_on_escape(key_press)?
            || self.handle_terminal_insert_key(key_press)?
            || self.feed_pending_grammar(key_press)?
            || self.start_text_object_grammar(key_press)?
            || self.feed_surround_line(key_press)?
            || self.accumulate_count_digit(key_press)?;
        if consumed {
            return Ok(true);
        }

        self.dispatch_pending_keys(key_press)?;
        Ok(false)
    }

    #[cfg(any(feature = "plugins", feature = "lsp"))]
    fn capture_popup_key(&mut self, key_press: Key) -> Result<bool, RiftError> {
        #[cfg(feature = "plugins")]
        if self.plugin_ui_owns_popup() {
            return Ok(false);
        }
        if !self.popup.is_open() {
            return Ok(false);
        }
        if key_press.is(Key::ESC) {
            self.popup.close();
            self.update_state_and_render(key_press, Command::Noop)?;
            return Ok(true);
        }
        let scroll = if key_press.is(Key::char('j')) || key_press.is(Key::DOWN) {
            Some(1)
        } else if key_press.is(Key::char('k')) || key_press.is(Key::UP) {
            Some(-1)
        } else if key_press.is(Key::PAGE_DOWN) {
            Some(10)
        } else if key_press.is(Key::PAGE_UP) {
            Some(-10)
        } else {
            None
        };
        let Some(delta) = scroll else {
            return Ok(false);
        };
        self.popup.scroll(delta);
        self.update_state_and_render(key_press, Command::Noop)?;
        Ok(true)
    }

    fn cancel_operator_on_escape(&mut self, key_press: Key) -> Result<bool, RiftError> {
        // Escape always cancels OperatorPending, regardless of keymap overrides.
        if key_press.is(Key::ESC) && self.current_mode == Mode::OperatorPending {
            self.set_mode(Mode::Normal);
            self.input.keys.clear();
            self.input.count = 0;
            self.input.grammar = None;
            self.update_state_and_render(key_press, Command::Noop)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn handle_terminal_insert_key(&mut self, key_press: Key) -> Result<bool, RiftError> {
        // Handle terminal input
        let is_terminal_insert = if let Some(doc) = self
            .document_manager
            .get_document(self.active_document_id())
        {
            doc.is_terminal() && self.current_mode == Mode::Insert
        } else {
            false
        };
        if !is_terminal_insert {
            return Ok(false);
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
            self.update_state_and_render(key_press, crate::command::Command::Noop)?;
            return Ok(true);
        }

        let bytes = key_press.to_vt100_bytes();
        if let Some(doc) = self
            .document_manager
            .get_document_mut(self.active_document_id())
        {
            if let Some(term) = doc.terminal_mut() {
                if !bytes.is_empty() {
                    term.scroll_to_bottom();
                    term.write(&bytes);
                }
            }
        }
        self.flush_coalesced_render_if_idle()?;
        Ok(true)
    }

    fn feed_pending_grammar(&mut self, key_press: Key) -> Result<bool, RiftError> {
        let Some(grammar) = self.input.grammar.take() else {
            return Ok(false);
        };
        self.advance_pending_grammar(grammar, key_press);
        self.clamp_normal_cursor();
        self.update_state_and_render(key_press, crate::command::Command::Noop)?;
        Ok(true)
    }

    fn start_text_object_grammar(&mut self, key_press: Key) -> Result<bool, RiftError> {
        // 'i'/'a'/'I'/'A' in OperatorPending start the text-object grammar.
        if self.current_mode != Mode::OperatorPending || !self.input.keys.is_empty() {
            return Ok(false);
        }
        let Some(ch) = key_press.text() else {
            return Ok(false);
        };
        let Some(modifier) = crate::text_objects::modifier_for_key(ch) else {
            return Ok(false);
        };
        self.input.grammar = Some(pending_grammar::PendingGrammar::TextObject(
            text_object_input::PendingTextObject::new(modifier),
        ));
        self.update_state_and_render(key_press, crate::command::Command::Noop)?;
        Ok(true)
    }

    fn feed_surround_line(&mut self, key_press: Key) -> Result<bool, RiftError> {
        let is_surround_add = matches!(
            self.input.operator,
            Some(super::pending_grammar::PendingOperator::SurroundAdd(_))
        );
        let is_second_g = self.current_mode == Mode::OperatorPending
            && self.input.keys.is_empty()
            && key_press.is(Key::char('g'));
        if !is_surround_add || !is_second_g {
            return Ok(false);
        }

        self.handle_action(&Action::Editor(EditorAction::SurroundGiveLine));
        self.update_state_and_render(key_press, crate::command::Command::Noop)?;
        Ok(true)
    }

    fn accumulate_count_digit(&mut self, key_press: Key) -> Result<bool, RiftError> {
        let Some(ch) = key_press.text() else {
            return Ok(false);
        };
        if !ch.is_ascii_digit() || (ch == '0' && self.input.count == 0) {
            return Ok(false);
        }
        if !self.input.keys.is_empty()
            || matches!(
                self.current_mode,
                Mode::Insert | Mode::Replace | Mode::Command | Mode::Search | Mode::Rename
            )
        {
            return Ok(false);
        }
        let digit = ch.to_digit(10).unwrap() as usize;
        if self.current_mode == Mode::OperatorPending && self.input.operator_count == 0 {
            self.input.operator_count = self.input.count.max(1);
            self.input.count = digit;
        } else {
            self.input.count = self.input.count.saturating_mul(10).saturating_add(digit);
        }
        // Update UI? (Render pending count)
        self.update_state_and_render(key_press, crate::command::Command::Noop)?;
        Ok(true)
    }

    fn dispatch_pending_keys(&mut self, key_press: Key) -> Result<(), RiftError> {
        use crate::keymap::trie::MatchResult;

        // Push key to pending buffer
        self.input.keys.push(key_press);

        // Input Processing Loop (allows backtracking)
        loop {
            let context = self.resolve_key_context();

            let match_result = self.lookup_key_sequence(context, &self.input.keys);

            match match_result {
                MatchResult::Exact(action) => {
                    let action = action.clone();
                    self.input.keys.clear();

                    let _handled = self.handle_action(&action);

                    if self.current_mode != Mode::OperatorPending
                        && !matches!(
                            self.input.grammar,
                            Some(pending_grammar::PendingGrammar::ReplaceChar)
                        )
                    {
                        self.input.count = 0;
                    }

                    self.update_state_and_render(key_press, crate::command::Command::Noop)?;
                    break;
                }
                MatchResult::Ambiguous(action) => {
                    if let Action::Editor(EditorAction::Operator(_)) = action {
                        let action = action.clone();
                        self.input.keys.clear();
                        self.scheduler.key_sequence_started_at = None;
                        self.handle_action(&action);
                        self.update_state_and_render(key_press, crate::command::Command::Noop)?;
                        break;
                    }
                    self.scheduler
                        .key_sequence_started_at
                        .get_or_insert_with(crate::time::Instant::now);
                    self.update_state_and_render(key_press, crate::command::Command::Noop)?;
                    break;
                }
                MatchResult::Prefix => {
                    self.scheduler
                        .key_sequence_started_at
                        .get_or_insert_with(crate::time::Instant::now);
                    self.update_state_and_render(key_press, crate::command::Command::Noop)?;
                    break;
                }
                MatchResult::None => {
                    if self.input.keys.len() > 1 {
                        if self.retry_without_last_key(context) {
                            continue;
                        }
                    } else {
                        self.handle_single_unmatched_key();
                    }

                    self.update_state_and_render(key_press, crate::command::Command::Noop)?;
                    break;
                }
            }
        }
        Ok(())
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

#[cfg(test)]
#[path = "terminal_frame_tests.rs"]
mod terminal_frame_tests;
