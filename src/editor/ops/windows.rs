#[path = "../../split/tree.rs"]
pub(crate) mod tree;
#[path = "../../split/window.rs"]
pub(crate) mod window;

use super::super::{Editor, PanelKind, PanelLayout};
use crate::document::manager::{Placement, RemovalIntent};
use crate::document::DocumentId;
#[cfg(feature = "plugins")]
use crate::plugin::events::EventPayload;
use crate::split::navigation::Direction;
use crate::split::tree::SplitDirection;
use crate::split::window::WindowId;
use crate::term::TerminalBackend;
#[cfg(feature = "plugins")]
use crate::viewport::ScrollPosition;
use crate::viewport::Viewport;

#[derive(Clone, Copy)]
pub(in crate::editor) enum PanelSplit {
    Beside(DocumentId),
    Below,
}

#[cfg(feature = "plugins")]
pub(in crate::editor) struct PluginSplit {
    pub(in crate::editor) new: WindowId,
    pub(in crate::editor) target: WindowId,
    pub(in crate::editor) direction: Direction,
    pub(in crate::editor) buf: Option<DocumentId>,
    pub(in crate::editor) size: Option<usize>,
    pub(in crate::editor) focus: bool,
}
impl<T: TerminalBackend> Editor<T> {
    fn window_layouts(&self) -> Vec<crate::split::layout::WindowLayout> {
        let size = self
            .term
            .get_size()
            .unwrap_or(crate::term::Size { rows: 24, cols: 80 });
        self.split_tree
            .compute_layout(size.rows as usize, size.cols as usize)
    }

    pub(in crate::editor) fn open_split_panel(
        &mut self,
        kind: PanelKind,
        list: crate::document::Document,
        private_preview: Option<crate::document::Document>,
        placement: PanelSplit,
    ) -> bool {
        if self.panel_layout.is_some() {
            self.notify(
                crate::notification::NotificationType::Warning,
                "Close the current panel before opening another".to_string(),
            );
            return false;
        }
        let original_win = self.split_tree.focused_window_id();
        let original_doc_id = self.active_document_id();
        let dir_doc_id = self.open_buffer(list, Placement::Private);
        let private_preview = private_preview.map(|doc| self.open_buffer(doc, Placement::Private));
        let (direction, target) = match placement {
            PanelSplit::Beside(target) => (SplitDirection::Vertical, target),
            PanelSplit::Below => (SplitDirection::Horizontal, dir_doc_id),
        };
        let Some(new_win) = self.split_window_beside(original_win, direction, target) else {
            for id in [Some(dir_doc_id), private_preview].into_iter().flatten() {
                let _ = self.close_buffer(id, RemovalIntent::Force);
            }
            return false;
        };
        let (dir_win_id, preview_win_id) = match placement {
            PanelSplit::Beside(_) => (original_win, new_win),
            PanelSplit::Below => (new_win, original_win),
        };
        self.focus_window_showing(dir_win_id, dir_doc_id);
        self.panel_layout = Some(PanelLayout {
            kind,
            dir_win_id,
            preview_win_id,
            dir_doc_id,
            preview_doc_id: private_preview.unwrap_or(original_doc_id),
            original_doc_id,
        });
        true
    }

    pub(crate) fn split_window(
        &mut self,
        direction: SplitDirection,
        doc_id: DocumentId,
    ) -> Option<WindowId> {
        let focused_id = self.split_tree.focused_window_id();
        let new_id = self.split_window_beside(focused_id, direction, doc_id)?;
        self.focus_window(new_id);
        Some(new_id)
    }

    pub(crate) fn split_window_beside(
        &mut self,
        win: WindowId,
        direction: SplitDirection,
        doc_id: DocumentId,
    ) -> Option<WindowId> {
        if self.panel_owns_private_buffer(doc_id) {
            return None;
        }
        let size = self
            .term
            .get_size()
            .unwrap_or(crate::term::Size { rows: 24, cols: 80 });
        let opened = self.split_tree.split(
            direction,
            win,
            doc_id,
            size.rows as usize,
            size.cols as usize,
        )?;
        self.initialize_split_view();
        self.request_full_redraw();
        #[cfg(feature = "plugins")]
        self.raise(EventPayload::WinNew {
            win: opened.get(),
            buf: doc_id,
        });
        Some(opened)
    }

    pub(crate) fn split_window_before(
        &mut self,
        win: WindowId,
        direction: SplitDirection,
        doc_id: DocumentId,
        ratio: f64,
    ) -> Option<WindowId> {
        if self.panel_owns_private_buffer(doc_id) {
            return None;
        }
        let size = self
            .term
            .get_size()
            .unwrap_or(crate::term::Size { rows: 24, cols: 80 });
        let opened = self.split_tree.split_before_with_ratio(
            direction,
            win,
            doc_id,
            size.rows as usize,
            size.cols as usize,
            ratio,
        )?;
        self.initialize_split_view();
        self.request_full_redraw();
        #[cfg(feature = "plugins")]
        self.raise(EventPayload::WinNew {
            win: opened.get(),
            buf: doc_id,
        });
        Some(opened)
    }

    fn initialize_split_view(&mut self) {
        if self.split_tree.window_count() == 2 {
            let scroll = self.render_system.viewport.scroll_position();
            let focused = self.split_tree.focused_window_id();
            if let Some(window) = self.split_tree.get_window_mut(focused) {
                window.viewport.set_scroll_position(scroll);
            }
        }
    }

    pub(crate) fn close_window(&mut self, id: WindowId) -> bool {
        if self
            .panel_layout
            .as_ref()
            .is_some_and(|layout| layout.contains_window(id))
        {
            return false;
        }
        #[cfg(feature = "plugins")]
        let Some(buf) = self
            .split_tree
            .get_window(id)
            .map(|window| window.document_id)
        else {
            return false;
        };
        #[cfg(not(feature = "plugins"))]
        if self.split_tree.get_window(id).is_none() {
            return false;
        }
        if id == self.split_tree.focused_window_id() {
            let Some(next_id) = self.split_tree.window_after_close(id) else {
                return false;
            };
            let next_buf = self
                .split_tree
                .get_window(next_id)
                .expect("window in layout")
                .document_id;
            #[cfg(feature = "plugins")]
            self.raise(EventPayload::WinLeave { win: id.get(), buf });
            if self
                .focus_document_with(next_buf, |editor| {
                    editor.save_focused_view();
                    editor.split_tree.close_window(id);
                    editor.restore_focused_view();
                })
                .is_err()
            {
                return false;
            }
            #[cfg(feature = "plugins")]
            self.raise(EventPayload::WinEnter {
                win: next_id.get(),
                buf: next_buf,
            });
        } else if !self.split_tree.close_window(id) {
            return false;
        } else if self.split_tree.window_count() == 1 {
            self.restore_focused_view();
        }
        self.request_full_redraw();
        #[cfg(feature = "plugins")]
        self.raise(EventPayload::WinClosed { win: id.get(), buf });
        true
    }

    fn restore_focused_view(&mut self) {
        if self.split_tree.window_count() == 1 {
            let scroll = self.split_tree.focused_window().viewport.scroll_position();
            self.render_system.viewport.set_scroll_position(scroll);
        }
        let buf = self.active_document_id();
        let id = self.split_tree.focused_window_id();
        let Some(cursor) = self
            .split_tree
            .get_window_mut(id)
            .and_then(|window| window.saved_cursor.take())
        else {
            return;
        };
        if let Some(doc) = self.document_manager.get_document_mut(buf) {
            let _ = doc.set_cursor(
                cursor.min(doc.buffer().len()),
                crate::document::ops::CursorCause::Programmatic,
            );
        }
    }

    pub(super) fn save_focused_view(&mut self) {
        let scroll = self.focused_viewport().scroll_position();
        self.active_document().save_view_state(scroll);
        if self.split_tree.window_count() == 1 {
            return;
        }
        let id = self.split_tree.focused_window_id();
        let buf = self.active_document_id();
        if !self
            .split_tree
            .windows()
            .any(|(other, window)| *other != id && window.document_id == buf)
        {
            return;
        }
        let cursor = self.active_document().buffer().cursor();
        if let Some(window) = self.split_tree.get_window_mut(id) {
            window.saved_cursor = Some(cursor);
        }
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) fn set_window_cursor(
        &mut self,
        id: WindowId,
        buf: DocumentId,
        chars: usize,
    ) {
        let Some(window) = self.split_tree.get_window(id) else {
            return;
        };
        if window.document_id != buf {
            return;
        }
        if id == self.split_tree.focused_window_id() {
            if let Some(doc) = self.document_manager.get_document_mut(buf) {
                let _ = doc.set_cursor(chars, crate::document::ops::CursorCause::Programmatic);
            }
        } else if let Some(window) = self.split_tree.get_window_mut(id) {
            window.saved_cursor = Some(chars);
        }
    }

    pub(crate) fn move_window(&mut self, id: WindowId, direction: Direction) -> bool {
        let layouts = self.window_layouts();
        if !self.split_tree.move_window(id, direction, &layouts) {
            return false;
        }
        self.request_full_redraw();
        #[cfg(feature = "plugins")]
        self.raise(EventPayload::WinMoved { win: id.get() });
        true
    }

    pub(crate) fn swap_windows(&mut self) -> bool {
        let focused_id = self.split_tree.focused_window_id();
        let Some(prev_id) = self.split_tree.previous_window() else {
            return false;
        };
        self.exchange_windows(focused_id, prev_id)
    }

    pub(crate) fn exchange_windows(&mut self, first: WindowId, second: WindowId) -> bool {
        let focused_id = self.split_tree.focused_window_id();
        let (Some(first_buf), Some(second_buf)) = (
            self.split_tree
                .get_window(first)
                .map(|window| window.document_id),
            self.split_tree
                .get_window(second)
                .map(|window| window.document_id),
        ) else {
            return false;
        };
        if first == second {
            return false;
        }
        if focused_id == first || focused_id == second {
            let next_buf = if focused_id == first {
                second_buf
            } else {
                first_buf
            };
            if self
                .focus_document_with(next_buf, |editor| {
                    editor.save_focused_view();
                    editor.split_tree.exchange_windows(first, second);
                    editor.restore_focused_view();
                })
                .is_err()
            {
                return false;
            }
        } else if !self.split_tree.exchange_windows(first, second) {
            return false;
        }
        self.request_full_redraw();
        #[cfg(feature = "plugins")]
        self.raise(EventPayload::WinSwapped {
            win1: first.get(),
            win2: second.get(),
        });
        true
    }

    pub(crate) fn resize_window(&mut self, id: WindowId, direction: SplitDirection, delta: i32) {
        let layouts = self.window_layouts();
        self.split_tree
            .resize(id, direction, f64::from(delta), &layouts);
        self.request_full_redraw();
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) fn split_window_for_plugin(
        &mut self,
        request: &PluginSplit,
    ) -> Result<(), String> {
        let target_buf = self
            .split_tree
            .get_window(request.target)
            .map(|window| window.document_id)
            .ok_or_else(|| format!("window {} is closed", request.target))?;
        let buf = request.buf.unwrap_or(target_buf);
        if self.document_manager.get_document(buf).is_none() {
            return Err(format!("no open buffer {}", buf.get()));
        }
        if !self.split_tree.claim_plugin_id(request.new) {
            return Err("window id was not reserved".to_string());
        }
        let (axis, before) = match request.direction {
            Direction::Right => (SplitDirection::Vertical, false),
            Direction::Left => (SplitDirection::Vertical, true),
            Direction::Down => (SplitDirection::Horizontal, false),
            Direction::Up => (SplitDirection::Horizontal, true),
        };
        let attempt = if before {
            self.split_window_before(request.target, axis, buf, 0.5)
        } else {
            self.split_window_beside(request.target, axis, buf)
        };
        self.split_tree.abandon_plugin_id();
        let opened = attempt.ok_or_else(|| "window cannot be split".to_string())?;
        if let Some(size) = request.size {
            let layouts = self.window_layouts();
            if let Some(layout) = layouts.iter().find(|layout| layout.window_id == opened) {
                let current = match axis {
                    SplitDirection::Vertical => layout.cols,
                    SplitDirection::Horizontal => layout.rows,
                };
                let delta = i32::try_from(size).unwrap_or(i32::MAX)
                    - i32::try_from(current).unwrap_or(i32::MAX);
                self.resize_window(opened, axis, delta);
            }
        }
        if request.focus {
            self.focus_window(opened);
        }
        Ok(())
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) fn set_window_option(
        &mut self,
        id: WindowId,
        name: &str,
        value: &str,
    ) -> Result<(), String> {
        let resolver = crate::command_line::settings::resolver::SettingsResolver::new(
            crate::document::definitions::create_document_settings_registry(),
            crate::state::definitions::create_settings_registry(),
        );
        let mut scratch = crate::document::definitions::DocumentOptions::default();
        let mut global = crate::state::UserSettings::new();
        resolver
            .set(name, Some(value), &mut scratch, &mut global)
            .map_err(|error| error.message)?;
        let window = self
            .split_tree
            .get_window_mut(id)
            .ok_or_else(|| format!("window {id} is closed"))?;
        match name {
            "number" => window.options.number = Some(scratch.show_line_numbers()),
            "wrap" => window.options.wrap = scratch.wrap().cloned(),
            other => return Err(format!("option \"{other}\" is not window-local")),
        }
        self.request_full_redraw();
        Ok(())
    }

    pub(crate) fn equalize_windows(&mut self) {
        let proportional = self.state.settings.equalize_proportional();
        self.split_tree.equalize(proportional);
        self.request_full_redraw();
    }

    pub(crate) fn navigate_window(&mut self, direction: Direction) {
        let layouts = self.window_layouts();
        if let Some(target_id) = self.split_tree.navigate(direction, &layouts) {
            self.focus_window(target_id);
        }
    }

    pub(crate) fn focus_previous_window(&mut self) {
        if let Some(target_id) = self.split_tree.previous_window() {
            self.focus_window(target_id);
        }
    }

    pub(crate) fn focus_window(&mut self, target: WindowId) {
        if let Some(window) = self.split_tree.get_window(target) {
            self.focus_window_showing(target, window.document_id);
        }
    }

    pub(crate) fn focus_window_showing(&mut self, target: WindowId, buf: DocumentId) {
        if !self.window_accepts_buffer(target, buf) {
            return;
        }
        let Some(target_buf) = self
            .split_tree
            .get_window(target)
            .map(|window| window.document_id)
        else {
            return;
        };
        let old_win = self.split_tree.focused_window_id();
        let old_buf = self.active_document_id();
        if old_win == target {
            if old_buf != buf {
                let _ = self.focus_document(buf);
            }
            return;
        }
        #[cfg(feature = "plugins")]
        self.raise(EventPayload::WinLeave {
            win: old_win.get(),
            buf: old_buf,
        });
        if self
            .focus_document_with(buf, |editor| {
                editor.save_focused_view();
                editor.split_tree.set_focus(target);
                if target_buf == buf {
                    editor.restore_focused_view();
                } else {
                    editor.show_in_window(target, buf);
                }
            })
            .is_ok()
        {
            self.request_frame();
            #[cfg(feature = "plugins")]
            self.raise(EventPayload::WinEnter {
                win: target.get(),
                buf,
            });
        }
    }

    fn panel_owns_private_buffer(&self, id: DocumentId) -> bool {
        self.panel_layout.as_ref().is_some_and(|layout| {
            layout.requires_buffer(id) && self.document_manager.is_private(id)
        })
    }

    pub(in crate::editor) fn window_accepts_buffer(
        &self,
        window: WindowId,
        id: DocumentId,
    ) -> bool {
        let Some(layout) = &self.panel_layout else {
            return true;
        };
        if let Some(required) = layout.required_buffer(window) {
            id == required
        } else if window == layout.preview_win_id {
            !self.document_manager.is_private(id)
        } else {
            !self.panel_owns_private_buffer(id)
        }
    }

    pub(in crate::editor) fn focused_viewport(&self) -> &Viewport {
        if self.split_tree.window_count() == 1 {
            &self.render_system.viewport
        } else {
            &self.split_tree.focused_window().viewport
        }
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) fn window_view(&self, id: WindowId) -> Option<&Viewport> {
        let window = self.split_tree.get_window(id)?;
        if self.split_tree.window_count() == 1 {
            Some(&self.render_system.viewport)
        } else {
            Some(&window.viewport)
        }
    }

    #[cfg(feature = "plugins")]
    fn window_view_mut(&mut self, id: WindowId) -> Option<&mut Viewport> {
        self.split_tree.get_window(id)?;
        if self.split_tree.window_count() == 1 {
            Some(&mut self.render_system.viewport)
        } else {
            self.window_viewport_mut(id)
        }
    }

    #[cfg(feature = "plugins")]
    fn focused_viewport_mut(&mut self) -> &mut Viewport {
        let id = self.split_tree.focused_window_id();
        self.window_view_mut(id).expect("focused window must exist")
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) fn scroll_window_view(&mut self, id: WindowId, top: usize, left: usize) {
        let visual = self.split_tree.get_window(id).and_then(|window| {
            let doc = self.document_manager.get_document(window.document_id)?;
            let width = self
                .window_view(id)?
                .visible_cols()
                .saturating_sub(self.window_gutter_width(id, doc))
                .max(1);
            let (wrap_width, tab_width) = super::super::resolve_wrap_params(
                doc,
                window.options.wrap.as_ref(),
                width,
                self.state.settings.soft_wrap(),
                self.state.settings.wrap_width(),
            )?;
            let buffer = doc.buffer();
            let eol_rows = doc
                .annotations
                .trailing_adornment_lines(self.state.settings.lsp().virtual_text, |byte| {
                    buffer.line_index.get_line_at(buffer.byte_to_char(byte))
                });
            let mut map =
                crate::wrap::DisplayMap::empty(wrap_width, tab_width).with_eol_rows(eol_rows);
            let line = top.min(buffer.get_total_lines().saturating_sub(1));
            map.extend_to_char(buffer, buffer.line_col_position(line, 0));
            Some(map.logical_to_first_visual(line))
        });
        self.set_window_scroll(id, top, left, visual.unwrap_or(top));
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) fn set_window_scroll(
        &mut self,
        id: WindowId,
        top: usize,
        left: usize,
        visual: usize,
    ) {
        if let Some(viewport) = self.window_view_mut(id) {
            viewport.set_scroll_position(ScrollPosition {
                top_line: top,
                top_visual_row: visual,
                left_col: left,
            });
        }
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) fn center_focused_view(&mut self, row: usize, total: usize) {
        self.focused_viewport_mut().center_on(row, total);
    }

    pub(in crate::editor) fn follow_document_cursor(&mut self, id: WindowId) {
        if let Some(window) = self.split_tree.get_window_mut(id) {
            window.saved_cursor = None;
        }
    }

    pub(crate) fn window_viewport_mut(
        &mut self,
        id: WindowId,
    ) -> Option<&mut crate::viewport::Viewport> {
        self.split_tree
            .get_window_mut(id)
            .map(|window| &mut window.viewport)
    }

    pub(crate) fn show_in_window(&mut self, win: WindowId, doc_id: DocumentId) {
        if !self.window_accepts_buffer(win, doc_id) {
            return;
        }
        let Some(doc) = self.document_manager.get_document(doc_id) else {
            return;
        };
        let scroll = doc.saved_view_state();
        if self.split_tree.set_window_document(win, doc_id, scroll) {
            if win == self.split_tree.focused_window_id() {
                self.restore_focused_view();
            }
            self.request_full_redraw();
        }
    }
}
