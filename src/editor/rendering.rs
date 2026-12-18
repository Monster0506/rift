use super::git_gutter;
use super::scheduler::FrameRequest;
use super::Editor;
use crate::error::{ErrorType, RiftError};
use crate::render;
#[cfg(test)]
use crate::screen_buffer::FrameStats;
use crate::split::layout::WindowLayout;
use crate::term::TerminalBackend;

use crate::buffer::TextBuffer;
use crate::document::Document;
use std::ops::Range;

struct PaintSyntax {
    highlights: Option<Vec<(Range<usize>, u32)>>,
    injections: Option<Vec<(Range<usize>, String)>>,
}

fn paint_syntax(doc: &mut Document, span: Range<usize>) -> PaintSyntax {
    let live = doc.ghost_preview().map_or_else(
        || span.clone(),
        |ghost| ghost.live_byte(span.start)..ghost.live_byte(span.end),
    );
    let mut highlights = doc.with_syntax(|syntax, buffer| syntax.highlights(buffer, live.clone()));
    let mut injections =
        doc.with_syntax(|syntax, buffer| syntax.injection_highlights_named(buffer, live));
    if let Some(ghost) = doc.ghost_preview() {
        for (range, _) in highlights.iter_mut().flatten() {
            *range = ghost.project_bytes(range.clone());
        }
        for (range, _) in injections.iter_mut().flatten() {
            *range = ghost.project_bytes(range.clone());
        }
    }
    PaintSyntax {
        highlights,
        injections,
    }
}

pub(super) fn paint_buffer(doc: &Document) -> &TextBuffer {
    doc.ghost_preview()
        .map_or_else(|| doc.buffer(), |ghost| &ghost.buffer)
}

fn paint_annotations(doc: &Document) -> &crate::annotations::AnnotationStore {
    doc.ghost_preview()
        .map_or(&doc.annotations, |ghost| &ghost.annotations)
}

fn paint_cursor(doc: &Document, cursor: usize) -> usize {
    doc.ghost_preview()
        .map_or(cursor, |ghost| ghost.project_char(cursor))
}

fn cursor_geometry(
    buffer: &TextBuffer,
    annotations: &crate::annotations::AnnotationStore,
    cursor: usize,
    tab_width: usize,
) -> (usize, usize) {
    let line = buffer.line_index.get_line_at(cursor);
    let start = buffer.line_index.get_line_start(line);
    let col = render::calculate_cursor_column_at(buffer, line, tab_width, cursor)
        + annotations.leading_width_in(buffer.char_to_byte(start), buffer.char_to_byte(cursor) + 1);
    (line, col)
}

type FrameState = (
    crate::document::DocumentId,
    bool,
    Option<std::sync::Arc<crate::wrap::DisplayMap>>,
    Option<(usize, usize, isize)>,
);

#[derive(Clone, Copy)]
struct WindowPass {
    needs_clear: bool,
    window_set_changed: bool,
    focused_doc_id: crate::document::DocumentId,
}

impl<T: TerminalBackend> Editor<T> {
    pub(in crate::editor) fn request_frame(&mut self) {
        if self.scheduler.frame_request == FrameRequest::None {
            self.scheduler.frame_request = FrameRequest::Paint;
        }
    }

    pub(in crate::editor) fn request_full_redraw(&mut self) {
        self.scheduler.frame_request = FrameRequest::Full;
    }

    pub(super) fn visible_buffer_replaced(&self) -> bool {
        self.split_tree.windows().any(|(_, window)| {
            self.document_manager
                .get_document(window.document_id)
                .is_some_and(crate::document::Document::buffer_replaced)
        })
    }

    fn apply_frame_invalidation(&mut self) {
        let mut full = std::mem::take(&mut self.scheduler.frame_request) == FrameRequest::Full;
        for (_, window) in self.split_tree.windows() {
            if let Some(doc) = self.document_manager.get_document_mut(window.document_id) {
                full |= doc.take_buffer_replaced();
            }
        }
        if full {
            self.render_system.viewport.mark_needs_full_redraw();
        }
    }

    pub(super) fn finish_key(&mut self, keypress: crate::key::Key) {
        let command = crate::command::Command::Noop;
        self.handle_mode_management(command);
        #[cfg(feature = "plugins")]
        self.raise_cmdline_changed();

        self.state.update_keypress(keypress);
        self.state.update_command(command);

        self.request_frame();
    }

    fn update_state(&mut self) -> Option<FrameState> {
        crate::perf_span!("update_state", crate::perf::PerfFields::default());
        self.apply_frame_invalidation();
        if self.split_tree.window_count() == 1 {
            let rows = self.render_system.viewport.visible_rows();
            let cols = self.render_system.viewport.visible_cols();
            if let Some(viewport) = self.window_viewport_mut(self.split_tree.focused_window_id()) {
                viewport.set_size(rows, cols);
            }
        }

        let doc_id = self.active_document_id();
        if let Some(doc) = self.document_manager.get_document_mut(doc_id) {
            doc.recompute_directory_highlights();
        }

        let (cursor_line, cursor_col, cursor_char, total_lines, is_terminal) = {
            let doc = self.document_manager.get_document(doc_id)?;
            let tab_width = doc.options().tab_width();
            let text = doc.buffer();
            let logical = cursor_geometry(text, &doc.annotations, text.cursor(), tab_width);
            self.state.update_cursor(logical.0, logical.1);
            let buffer = paint_buffer(doc);
            let cursor = buffer.cursor();
            let (line, col) = if doc.ghost_preview().is_some() {
                cursor_geometry(buffer, paint_annotations(doc), cursor, tab_width)
            } else {
                logical
            };
            doc.display_name()
                .as_ref()
                .clone_into(&mut self.state.file_name);
            self.state.is_dirty = doc.is_dirty();
            self.state.update_buffer_stats(
                doc.buffer().last_real_line() + 1,
                doc.buffer().len(),
                doc.options().line_ending(),
            );
            (
                line,
                col,
                cursor,
                buffer.get_total_lines(),
                doc.is_terminal(),
            )
        };

        self.refresh_search_highlights();
        self.prune_notifications();
        let gutter_width = self.active_gutter_cols(doc_id);

        let display_map = {
            crate::perf_span!("display_map_resolve", crate::perf::PerfFields::default());
            self.single_window_display_map(doc_id, cursor_char)
        };

        let needs_clear = if let Some(ref dm) = display_map {
            let visual_row = dm.char_to_visual_row(cursor_char);
            let total_visual = dm.total_visual_rows();
            self.render_system
                .viewport
                .update_visual(visual_row, 0, total_visual, gutter_width)
        } else {
            let viewport_col = if is_terminal { 0 } else { cursor_col };
            self.render_system
                .viewport
                .update(cursor_line, viewport_col, total_lines, gutter_width)
        };
        let motion = self.state.settings.motion;
        let render_system = &mut self.render_system;
        render_system
            .viewport
            .settle(&render_system.motion, &motion, needs_clear);

        let scroll_hint = self.scroll_hint(doc_id, display_map.is_some(), needs_clear);
        Some((doc_id, needs_clear, display_map, scroll_hint))
    }

    fn prune_notifications(&mut self) {
        self.state.notifications.prune_expired();
        let jobs = &self.job_manager;
        self.state
            .notifications
            .retain_jobs(|id| jobs.is_job_live(id));
        let exit = if self.render_system.motion.enabled {
            std::time::Duration::from_millis(self.state.settings.motion.notification)
        } else {
            std::time::Duration::ZERO
        };
        self.state
            .notifications
            .prune_leaving(self.render_system.motion.now, exit);
    }

    fn scroll_hint(
        &self,
        doc_id: crate::document::DocumentId,
        wrapped: bool,
        needs_clear: bool,
    ) -> Option<(usize, usize, isize)> {
        let vp = &self.render_system.viewport;
        let content_bottom = vp.visible_rows().saturating_sub(2);
        let (viewport_delta, horizontal) = if wrapped {
            (
                vp.top_visual_row().cast_signed() - vp.prev_top_visual_row().cast_signed(),
                false,
            )
        } else {
            (
                vp.top_line().cast_signed() - vp.prev_top_line().cast_signed(),
                vp.left_col() != vp.prev_left_col(),
            )
        };
        let delta = viewport_delta.saturating_add(
            self.document_manager
                .get_document(doc_id)
                .map_or(0, crate::document::Document::terminal_scroll),
        );
        (!needs_clear && !horizontal && delta != 0 && content_bottom >= 1).then_some((
            0,
            content_bottom,
            delta,
        ))
    }

    fn update_selection_highlights(&mut self) {
        crate::perf_span!(
            "update_selection_highlights",
            crate::perf::PerfFields::default()
        );
        let is_visual = self.current_mode.is_visual();
        let visual_anchor = self.visual_anchor();
        let visual_kind = self.current_mode.visual_range_kind();
        let Some(doc) = self
            .document_manager
            .get_document_mut(self.active_document_id())
        else {
            return;
        };
        let active = if is_visual {
            visual_anchor.zip(visual_kind).map(|(anchor, kind)| {
                crate::selection::Region::new(anchor, doc.buffer().cursor(), kind)
            })
        } else {
            None
        };
        let banked = doc.selections().sorted();
        if active.is_none()
            && banked.is_empty()
            && doc.annotations.query_kind("ui.selection").next().is_none()
        {
            return;
        }
        doc.sync_selection_annotations(active, &banked);
    }

    fn visible_document_ids(&self) -> Vec<crate::document::DocumentId> {
        let mut ids: Vec<crate::document::DocumentId> = self
            .split_tree
            .windows()
            .map(|(_, w)| w.document_id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// # Errors
    /// Returns an error if the frame fails to render or the terminal cannot be written.
    pub(super) fn update_and_render(&mut self) -> Result<(), RiftError> {
        let started = crate::time::Instant::now();
        self.render_system.motion = crate::motion::Frame::new(started, &self.scheduler.input_pace)
            .after(&self.render_system.motion);
        let visible = self.visible_document_ids();
        for &id in &visible {
            if let Some(doc) = self.document_manager.get_document_mut(id) {
                doc.sync_terminal_if_dirty();
            }
        }
        self.deliver_frame_events();
        #[cfg(feature = "plugins")]
        self.refresh_plugin_ui();
        #[cfg(feature = "plugins")]
        self.update_annotation_hover();
        self.update_selection_highlights();
        for (_, window) in self.split_tree.windows() {
            if let Some(doc) = self.document_manager.get_document_mut(window.document_id) {
                doc.refresh_ghost_preview();
            }
        }
        let result = self.paint_frame();
        self.scheduler.animation_at = self.render_system.motion.wake();
        if result.is_ok() {
            self.state.notifications.mark_rendered();
            self.scheduler.last_frame_at = Some(started);
            self.scheduler.background_frame_pending = false;
            for (_, window) in self.split_tree.windows() {
                if let Some(doc) = self.document_manager.get_document_mut(window.document_id) {
                    doc.clear_terminal_scroll();
                }
            }
        }
        result
    }

    fn paint_frame(&mut self) -> Result<(), RiftError> {
        #[cfg(feature = "perf_instrumentation")]
        let _frame_guard = crate::perf::begin_frame();

        let was_animating = self.split_frame.is_some();
        self.split_frame = self.split_motion.frame_root(
            self.split_tree.root(),
            &self.render_system.motion,
            &self.state.settings.motion,
        );
        if self.split_frame.is_none() {
            self.split_tree.forget_closed_windows();
        }
        let single = self.split_tree.window_count() == 1;
        if single && was_animating && self.split_frame.is_none() {
            self.render_system.viewport.mark_needs_full_redraw();
        }
        let multi_window = !single || self.split_frame.is_some();

        let Some((_doc_id, needs_clear, display_map, scroll_hint)) = self.update_state() else {
            return Ok(());
        };
        if multi_window {
            self.update_window_viewports();
        }

        #[cfg(any(feature = "plugins", feature = "lsp"))]
        self.render_popup();

        self.render_clipboard_tooltip();
        if self.post_paste_state.is_some() {
            self.render_system
                .compositor
                .clear_layer(crate::layer::LayerPriority::ANNOTATION_TOOLTIP);
        } else {
            let cursor_row = if self.split_tree.window_count() == 1 {
                self.single_window_cursor_row(display_map.as_deref())
            } else {
                self.cursor_screen_row()
            };
            self.render_annotation_tooltip(cursor_row);
        }

        self.render_explorer_diff_tooltip();

        self.stage_image_placements(multi_window);

        if multi_window {
            self.render_multi_window(needs_clear)
        } else {
            self.render(needs_clear, display_map.as_deref(), scroll_hint)
        }
    }

    /// Stages each visible image buffer with the cells below its summary line.
    fn stage_image_placements(&mut self, multi_window: bool) {
        let shows_image = |doc_id| {
            self.document_manager
                .get_document(doc_id)
                .is_some_and(|d| d.image().is_some())
        };
        let any_image = if multi_window {
            self.split_tree
                .windows()
                .any(|(_, w)| shows_image(w.document_id))
        } else {
            shows_image(self.active_document_id())
        };
        if !any_image {
            self.render_system.image_overlay.stage(Vec::new());
            return;
        }
        let windows: Vec<(crate::document::DocumentId, WindowLayout)> = if multi_window {
            let Ok(size) = self.term.get_size() else {
                self.render_system.image_overlay.stage(Vec::new());
                return;
            };
            self.frame_layouts((size.rows as usize).saturating_sub(1), size.cols as usize)
                .into_iter()
                .filter_map(|l| {
                    let doc_id = self.split_tree.drawable_window(l.window_id)?.document_id;
                    Some((doc_id, l))
                })
                .collect()
        } else {
            let vp = &self.render_system.viewport;
            vec![(
                self.split_tree.focused_window().document_id,
                WindowLayout {
                    window_id: self.split_tree.focused_window_id(),
                    row: 0,
                    col: 0,
                    rows: vp.visible_rows().saturating_sub(1),
                    cols: vp.visible_cols(),
                },
            )]
        };

        let soft_wrap = self.state.settings.soft_wrap();
        let mut placements = Vec::new();
        for (doc_id, layout) in windows {
            let Some(doc) = self.document_manager.get_document(doc_id) else {
                continue;
            };
            let Some(image) = doc.image() else {
                continue;
            };
            let gutter = if multi_window {
                self.window_gutter_width(layout.window_id, doc)
            } else {
                self.active_gutter_cols(doc_id)
            };
            let text_cols = layout.cols.saturating_sub(gutter);
            let summary_rows = if soft_wrap {
                doc.buffer().len().div_ceil(text_cols.max(1)).max(1)
            } else {
                1
            };
            if text_cols == 0 || layout.rows <= summary_rows {
                continue;
            }
            placements.push(crate::image_view::overlay::ImagePlacement {
                image: std::sync::Arc::clone(image),
                area: crate::layer::Rect::new(
                    layout.row + summary_rows,
                    layout.col + gutter,
                    layout.row + layout.rows - 1,
                    layout.col + layout.cols - 1,
                ),
            });
        }
        self.render_system.image_overlay.stage(placements);
    }

    pub(super) fn cursor_screen_row(&mut self) -> usize {
        let focused_id = self.split_tree.focused_window_id();
        let doc_id = self.active_document_id();
        let Some(doc) = self.document_manager.get_document(doc_id) else {
            return 0;
        };
        let cursor = paint_buffer(doc).cursor();
        if self.split_tree.window_count() == 1 {
            let display_map = self.single_window_display_map(doc_id, cursor);
            return self.single_window_cursor_row(display_map.as_deref());
        }
        let Ok(size) = self.term.get_size() else {
            return 0;
        };
        let layouts =
            self.frame_layouts((size.rows as usize).saturating_sub(1), size.cols as usize);
        let Some(layout) = layouts.iter().find(|l| l.window_id == focused_id) else {
            return 0;
        };
        let content_width = self.window_content_width(focused_id, doc, layout.cols);
        let line = paint_buffer(doc).get_line();
        let vp = &self.split_tree.focused_window().viewport;
        let (row_off, top_line, top_visual, rows) = (
            layout.row,
            vp.top_line(),
            vp.top_visual_row(),
            layout.rows + 1,
        );
        let row = self
            .resolve_display_map(doc_id, focused_id, content_width, cursor, rows, true)
            .map_or_else(
                || line.saturating_sub(top_line),
                |dm| dm.char_to_visual_row(cursor).saturating_sub(top_visual),
            );
        row_off + row
    }

    fn single_window_cursor_row(&self, display_map: Option<&crate::wrap::DisplayMap>) -> usize {
        let Some(doc) = self
            .document_manager
            .get_document(self.active_document_id())
        else {
            return 0;
        };
        let buffer = paint_buffer(doc);
        let vp = &self.render_system.viewport;
        display_map.map_or_else(
            || buffer.get_line().saturating_sub(vp.top_line()),
            |dm| {
                dm.char_to_visual_row(buffer.cursor())
                    .saturating_sub(vp.top_visual_row())
            },
        )
    }

    fn single_window_display_map(
        &mut self,
        doc_id: crate::document::DocumentId,
        cursor_char: usize,
    ) -> Option<std::sync::Arc<crate::wrap::DisplayMap>> {
        let content_width = self
            .render_system
            .viewport
            .visible_cols()
            .saturating_sub(self.active_gutter_cols(doc_id))
            .max(1);
        let rows = self.render_system.viewport.visible_rows();
        self.resolve_display_map(
            doc_id,
            self.split_tree.focused_window_id(),
            content_width,
            cursor_char,
            rows,
            true,
        )
    }

    pub(super) fn resolve_display_map_cached(
        &mut self,
        doc_id: crate::document::DocumentId,
        content_width: usize,
        cursor_char: usize,
        extend_margin_rows: usize,
    ) -> Option<std::sync::Arc<crate::wrap::DisplayMap>> {
        self.resolve_display_map(
            doc_id,
            self.split_tree.focused_window_id(),
            content_width,
            cursor_char,
            extend_margin_rows,
            false,
        )
    }

    fn window_virtual_text(&self, window: crate::split::window::WindowId) -> bool {
        self.split_tree.drawable_window(window).map_or_else(
            || self.state.settings.lsp().virtual_text,
            |window| window.options.lsp_virtual_text(&self.state.settings),
        )
    }

    fn resolve_display_map(
        &mut self,
        doc_id: crate::document::DocumentId,
        window: crate::split::window::WindowId,
        content_width: usize,
        cursor_char: usize,
        extend_margin_rows: usize,
        paint: bool,
    ) -> Option<std::sync::Arc<crate::wrap::DisplayMap>> {
        let entry = self.take_display_map_entry(
            doc_id,
            window,
            content_width,
            cursor_char,
            extend_margin_rows,
            paint,
        )?;
        let map = entry.map.clone();
        self.store_display_map_entry(entry);
        map
    }

    pub(super) fn store_display_map_entry(&mut self, entry: super::DisplayMapCacheEntry) {
        const CACHE_CAP: usize = 8;
        if self.display_map_cache.len() >= CACHE_CAP {
            self.display_map_cache.remove(0);
        }
        self.display_map_cache.push(entry);
    }

    pub(super) fn take_display_map_entry(
        &mut self,
        doc_id: crate::document::DocumentId,
        window: crate::split::window::WindowId,
        content_width: usize,
        cursor_char: usize,
        extend_margin_rows: usize,
        paint: bool,
    ) -> Option<super::DisplayMapCacheEntry> {
        use std::sync::Arc;
        let include_lsp = self.window_virtual_text(window);
        let doc = self.document_manager.get_document_mut(doc_id)?;
        let ghost = paint && doc.ghost_preview().is_some();
        let edits = if ghost {
            Vec::new()
        } else {
            doc.take_char_edits()
        };
        let (buffer, annotations) = if ghost {
            (paint_buffer(doc), paint_annotations(doc))
        } else {
            (doc.buffer(), &doc.annotations)
        };
        let revision = buffer.revision();
        let buf_len = buffer.len();
        let annotations_revision = doc.annotations.revision();
        let params = super::window_wrap_params(
            doc,
            self.split_tree.drawable_window(window),
            content_width,
            &self.state.settings,
        );
        let eol_rows = || {
            annotations.trailing_adornment_lines(include_lsp, |b| {
                buffer.line_index.get_line_at(buffer.byte_to_char(b))
            })
        };

        let mut map: Option<Arc<crate::wrap::DisplayMap>> = None;
        let slot = self.display_map_cache.iter().position(|e| {
            e.doc_id == doc_id
                && e.content_width == content_width
                && e.ghost == ghost
                && e.lsp_virtual_text == include_lsp
        });
        if let Some(pos) = slot {
            let entry = self.display_map_cache.remove(pos);
            let valid = match (&params, &entry.map) {
                (None, None) => true,
                (Some((w, tw)), Some(m)) => m.wrap_width == *w && m.tab_width == *tw,
                _ => false,
            };
            if valid {
                if entry.revision == revision && entry.buf_len == buf_len {
                    let same_rows = entry.annotations_revision == annotations_revision
                        || entry
                            .map
                            .as_deref()
                            .is_none_or(|m| m.eol_rows() == eol_rows());
                    if same_rows {
                        map = entry.map;
                    }
                } else if entry.revision.wrapping_add(edits.len() as u64) == revision {
                    if let Some(combined) = combine_char_edits(&edits) {
                        if let Some(mut m) = entry.map {
                            if Arc::make_mut(&mut m).apply_edit(
                                buffer,
                                combined.pos,
                                combined.del,
                                combined.ins,
                                eol_rows(),
                            ) {
                                map = Some(m);
                            }
                        }
                    }
                }
            }
        }

        let mut map = map.or_else(|| {
            params.map(|(w, tw)| {
                Arc::new(crate::wrap::DisplayMap::empty(w, tw).with_eol_rows(eol_rows()))
            })
        });

        let already_covered = map
            .as_deref()
            .is_some_and(|m| !m.needs_extension(cursor_char, extend_margin_rows));
        if !already_covered {
            if let Some(m) = map.as_mut() {
                let mm = Arc::make_mut(m);
                mm.extend_to_char(buffer, cursor_char);
                let row = mm.char_to_visual_row(cursor_char);
                mm.extend_to_row(buffer, row + extend_margin_rows + 1);
            }
        }

        Some(super::DisplayMapCacheEntry {
            doc_id,
            revision,
            ghost,
            buf_len,
            content_width,
            annotations_revision,
            lsp_virtual_text: include_lsp,
            map,
        })
    }

    fn window_content_width(
        &self,
        window: crate::split::window::WindowId,
        doc: &crate::document::Document,
        cols: usize,
    ) -> usize {
        cols.saturating_sub(self.window_gutter_width(window, doc))
            .max(1)
    }

    fn render_clipboard_tooltip(&mut self) {
        crate::perf_span!(
            "render_clipboard_tooltip",
            crate::perf::PerfFields::default()
        );
        let Some(selected) = self.post_paste_state.as_ref().map(|s| s.ring_index) else {
            self.render_system
                .compositor
                .clear_layer(crate::layer::LayerPriority::CLIPBOARD_TOOLTIP);
            return;
        };
        let foreground = self.state.settings.editor_fg();
        let background = self.state.settings.editor_bg();
        self.system_clipboard_cache.refresh_if_stale();
        let layer = self
            .render_system
            .compositor
            .get_layer_mut(crate::layer::LayerPriority::CLIPBOARD_TOOLTIP);
        layer.clear();
        crate::clipboard::ClipboardTooltip::render(
            &self.clipboard_ring,
            selected,
            self.system_clipboard_cache.text(),
            layer,
            foreground,
            background,
        );
    }

    #[cfg(test)]
    /// # Errors
    /// Returns an error if the cursor or output cannot be written, or the compositor fails.
    pub(super) fn render_to_terminal(
        &mut self,
        needs_clear: bool,
    ) -> Result<FrameStats, RiftError> {
        self.term.hide_cursor()?;
        let stats = self
            .render_system
            .compositor
            .render_to_terminal(&mut self.term, needs_clear, &[])
            .map_err(|e| {
                RiftError::new(
                    ErrorType::Internal,
                    crate::constants::errors::RENDER_FAILED,
                    e.to_string(),
                )
            })?;
        self.term.show_cursor()?;
        self.term.flush()?;
        Ok(stats)
    }

    fn render(
        &mut self,
        needs_clear: bool,
        display_map: Option<&crate::wrap::DisplayMap>,
        scroll_hint: Option<(usize, usize, isize)>,
    ) -> Result<(), RiftError> {
        crate::perf_span!("render_single_window", crate::perf::PerfFields::default());
        let doc_id = self.active_document_id();
        let Self {
            document_manager,
            render_system,
            state,
            split_tree,
            current_mode,
            term,
            input,
            kind_registry,
            ..
        } = self;

        let Some(doc) = document_manager.get_document_mut(doc_id) else {
            return Ok(());
        };
        doc.recompute_directory_highlights();

        let (start_logical, end_logical, start_byte, end_byte) =
            Self::visible_span(paint_buffer(doc), &render_system.viewport, display_map);
        let syntax = paint_syntax(doc, start_byte..end_byte);
        let buffer = paint_buffer(doc);
        let annotations = paint_annotations(doc);
        let projected_search = doc
            .ghost_preview()
            .filter(|_| !state.search_matches.is_empty())
            .map(|ghost| ghost.project_search(&state.search_matches));
        let capture_names = doc
            .syntax
            .as_ref()
            .map(crate::syntax::Syntax::capture_names);

        let annotation_styles = annotations.presentation_spans(
            state.settings.syntax_colors(),
            Some(kind_registry),
            start_byte..end_byte,
        );
        let annotation_adornments = annotations.line_adornments(
            state.settings.syntax_colors(),
            Some(kind_registry),
            start_byte..end_byte,
            start_logical..end_logical,
            split_tree
                .focused_window()
                .options
                .lsp_virtual_text(&state.settings),
            |b| buffer.line_index.get_line_at(buffer.byte_to_char(b)),
        );
        let annotation_inline = annotations.inline_adornments(
            state.settings.syntax_colors(),
            Some(kind_registry),
            start_byte..end_byte.saturating_add(1),
        );
        let annotation_concealed =
            Self::concealed_outside_cursor_line(buffer, annotations, start_byte..end_byte);

        let syntax_generation = Self::syntax_generation(doc);
        let annotations_revision = doc.annotations.revision();
        let kind_registry_generation = kind_registry.generation();
        let git_gutter_colors_data = git_gutter::git_gutter_render_colors(doc);

        let state = render::RenderState {
            buf: buffer,
            state,
            current_mode: *current_mode,
            pending_key: input.keys.last().copied(),
            pending_count: input.count,
            needs_clear,
            tab_width: doc.options().tab_width(),
            intrinsic: render::IntrinsicLayers {
                syntax: syntax.highlights.as_deref(),
                capture_map: capture_names,
                injections: syntax.injections.as_deref(),
                ghost: doc.ghost_preview(),
                projected_search: projected_search.as_deref(),
                terminal_cells: doc
                    .terminal_cell_colors()
                    .filter(|colors| !colors.is_empty()),
            },
            skip_content: false,
            cursor_row_offset: 0,
            cursor_col_offset: 0,
            cursor_viewport: None,
            terminal_cursor: doc.terminal_cursor(),
            git_gutter_colors: (!git_gutter_colors_data.is_empty())
                .then_some(&git_gutter_colors_data),
            annotation_styles: (!annotation_styles.is_empty()).then_some(&annotation_styles),
            annotation_adornments: (!annotation_adornments.is_empty())
                .then_some(&annotation_adornments),
            annotation_inline: (!annotation_inline.is_empty()).then_some(&annotation_inline),
            annotation_concealed: (!annotation_concealed.is_empty())
                .then_some(&annotation_concealed),
            show_line_numbers: split_tree.focused_window().shows_numbers(doc),
            display_map,
            scroll_hints: scroll_hint.as_slice(),
            syntax_generation,
            annotations_revision,
            kind_registry_generation,
        };

        let _ = render_system.render(term, &state)?;

        Ok(())
    }

    fn visible_span(
        buffer: &TextBuffer,
        viewport: &crate::viewport::Viewport,
        display_map: Option<&crate::wrap::DisplayMap>,
    ) -> (usize, usize, usize, usize) {
        let (start_logical, end_logical) = display_map.map_or_else(
            || {
                let start = viewport.top_line();
                let end = start + viewport.visible_rows();
                (start, end)
            },
            |dm| {
                let top_vr = viewport.top_visual_row();
                let bottom_vr = top_vr + viewport.visible_rows();
                let start_l = dm.get_visual_row(top_vr).map_or(0, |r| r.logical_line);
                let end_l = dm
                    .get_visual_row(
                        bottom_vr
                            .saturating_sub(1)
                            .min(dm.total_visual_rows().saturating_sub(1)),
                    )
                    .map_or_else(|| buffer.get_total_lines(), |r| r.logical_line + 1);
                (start_l, end_l)
            },
        );
        let start_char = buffer.line_index.get_start(start_logical).unwrap_or(0);
        let end_char = if end_logical < buffer.get_total_lines() {
            buffer
                .line_index
                .get_start(end_logical)
                .unwrap_or(buffer.len())
        } else {
            buffer.len()
        };
        (
            start_logical,
            end_logical,
            buffer.char_to_byte(start_char),
            buffer.char_to_byte(end_char),
        )
    }

    #[cfg(any(feature = "plugins", feature = "lsp"))]
    fn render_popup(&mut self) {
        crate::perf_span!("render_popup", crate::perf::PerfFields::default());
        #[cfg(feature = "plugins")]
        if self.plugin_floats.needs_paint() {
            let layer = self
                .render_system
                .compositor
                .get_layer_mut(crate::layer::LayerPriority::PLUGIN_FLOAT);
            let fg = self.state.settings.editor_fg();
            let bg = self.state.settings.editor_bg();
            self.plugin_floats.render_into(layer, fg, bg);
        }
        if self.popup.is_open() {
            let layer = self
                .render_system
                .compositor
                .get_layer_mut(crate::layer::LayerPriority::POPUP);
            layer.clear();
            let fg = self.state.settings.editor_fg();
            let bg = self.state.settings.editor_bg();
            self.popup.render_into_layer(layer, fg, bg);
        } else if self.popup.take_closed() {
            self.render_system
                .compositor
                .get_layer_mut(crate::layer::LayerPriority::POPUP)
                .clear();
        }
    }

    fn frame_layouts(&self, rows: usize, cols: usize) -> Vec<WindowLayout> {
        self.split_frame.as_ref().map_or_else(
            || self.split_tree.compute_layout(rows, cols),
            |root| crate::split::layout::node_layouts(root, rows, cols),
        )
    }

    fn update_window_viewports(&mut self) {
        crate::perf_span!(
            "update_window_viewports",
            crate::perf::PerfFields::default()
        );
        let soft_wrap = self.state.settings.soft_wrap();

        let Ok(size) = self.term.get_size() else {
            return;
        };
        let content_rows = (size.rows as usize).saturating_sub(1);
        let layouts = self.frame_layouts(content_rows, size.cols as usize);
        self.update_git_blame_wrap(&layouts, soft_wrap);
        self.sync_git_blame_cursor();

        for layout in &layouts {
            self.update_layout_viewport(layout, soft_wrap);
        }
        self.sync_partner_scroll(&layouts, soft_wrap);
    }

    fn update_git_blame_wrap(&mut self, layouts: &[WindowLayout], soft_wrap: bool) {
        let Some(partner_window_id) = self.git_blame_partner_window_id() else {
            return;
        };
        let focused_window_id = self.split_tree.focused_window_id();
        let focused_is_blame = self
            .document_manager
            .get_document(self.active_document_id())
            .is_some_and(super::super::document::Document::is_git_blame);
        let (blame_window_id, source_window_id) = if focused_is_blame {
            (focused_window_id, partner_window_id)
        } else {
            (partner_window_id, focused_window_id)
        };
        let source_cols = layouts
            .iter()
            .find(|layout| layout.window_id == source_window_id)
            .map(|layout| layout.cols);
        let source_doc_id = self
            .split_tree
            .get_window(source_window_id)
            .map(|window| window.document_id);
        let blame_doc_id = self
            .split_tree
            .get_window(blame_window_id)
            .map(|window| window.document_id);
        if let (Some(source_cols), Some(source_doc_id), Some(blame_doc_id)) =
            (source_cols, source_doc_id, blame_doc_id)
        {
            let blame_line_count = self
                .document_manager
                .get_document(blame_doc_id)
                .map_or(0, super::super::document::Document::git_blame_lines_len);
            let wrap_spec = self
                .document_manager
                .get_document(source_doc_id)
                .map(|source_doc| {
                    let source_window = self.split_tree.get_window(source_window_id);
                    let number = source_window.map_or_else(
                        || source_doc.options().show_line_numbers(),
                        |window| window.shows_numbers(source_doc),
                    );
                    let gutter_width = Self::line_number_gutter_width(source_doc, number);
                    let content_width = source_cols.saturating_sub(gutter_width).max(1);
                    let params = super::resolve_wrap_params(
                        source_doc,
                        source_window.and_then(|window| window.options.wrap.as_ref()),
                        content_width,
                        soft_wrap,
                        self.state.settings.wrap_width(),
                    );
                    let (wrap_width, tab_width) =
                        params.unwrap_or((0, source_doc.options().tab_width()));
                    (
                        (
                            source_doc_id,
                            wrap_width,
                            tab_width,
                            source_doc.buffer().revision(),
                        ),
                        params,
                    )
                });
            let already_current = wrap_spec.as_ref().is_some_and(|(key, _)| {
                self.document_manager
                    .get_document(blame_doc_id)
                    .is_some_and(|doc| doc.git_blame_wrap_key() == Some(*key))
            });
            if let Some((wrap_key, params)) = wrap_spec.filter(|_| !already_current) {
                let wrap_rows = self
                    .document_manager
                    .get_document(source_doc_id)
                    .map_or_default(|source_doc| match params {
                        Some((wrap_width, tab_width)) => {
                            let map = crate::wrap::DisplayMap::build(
                                source_doc.buffer(),
                                wrap_width,
                                tab_width,
                            );
                            (0..blame_line_count)
                                .map(|line| {
                                    let first = map.logical_to_first_visual(line);
                                    let next = if line + 1 < source_doc.buffer().get_total_lines() {
                                        map.logical_to_first_visual(line + 1)
                                    } else {
                                        map.total_visual_rows()
                                    };
                                    next.saturating_sub(first).max(1)
                                })
                                .collect()
                        }
                        None => vec![1; blame_line_count],
                    });
                if let Some(blame_doc) = self.document_manager.get_document_mut(blame_doc_id) {
                    blame_doc.set_git_blame_wrap_rows(wrap_key, wrap_rows);
                    self.follow_document_cursor(blame_window_id);
                }
            }
        }
    }

    fn update_layout_viewport(&mut self, layout: &WindowLayout, soft_wrap: bool) {
        let Some(window) = self.split_tree.drawable_window(layout.window_id) else {
            return;
        };
        let doc_id = window.document_id;

        let (cursor_pos, cursor_line, total_lines, viewport_col, gutter_width, terminal_resize) = {
            let Some(doc) = self.document_manager.get_document(doc_id) else {
                return;
            };
            let buffer = paint_buffer(doc);
            let cursor_pos = paint_cursor(doc, window.view_cursor(doc.buffer()));
            let (cursor_line, cursor_col) = cursor_geometry(
                buffer,
                paint_annotations(doc),
                cursor_pos,
                doc.options().tab_width(),
            );
            let total_lines = buffer.get_total_lines();
            let viewport_col = if doc.is_terminal() { 0 } else { cursor_col };
            let gutter_width = self.window_gutter_width(layout.window_id, doc);
            let terminal_resize = if doc.is_terminal() {
                let new_rows = u16::try_from(layout.rows).unwrap_or(u16::MAX);
                let new_cols = u16::try_from(layout.cols).unwrap_or(u16::MAX);
                let needs = doc
                    .terminal()
                    .is_some_and(|terminal| terminal.size != (new_rows, new_cols));
                if needs {
                    Some((new_rows, new_cols))
                } else {
                    None
                }
            } else {
                None
            };
            (
                cursor_pos,
                cursor_line,
                total_lines,
                viewport_col,
                gutter_width,
                terminal_resize,
            )
        };

        if let Some((new_rows, new_cols)) = terminal_resize.filter(|_| self.split_frame.is_none()) {
            if let Some(doc) = self.document_manager.get_document_mut(doc_id) {
                if let Some(terminal) = doc.terminal_mut() {
                    terminal.resize(new_rows, new_cols);
                }
                doc.sync_terminal_buffer();
                doc.clear_terminal_scroll();
            }
        }

        let Some(viewport) = self.window_viewport_mut(layout.window_id) else {
            return;
        };
        viewport.set_size(layout.rows + 1, layout.cols);
        let first = viewport.update(cursor_line, viewport_col, total_lines, gutter_width)
            || self.split_frame.is_some();

        if soft_wrap {
            let content_width = layout.cols.saturating_sub(gutter_width).max(1);
            if let Some(dm) = self.resolve_display_map(
                doc_id,
                layout.window_id,
                content_width,
                cursor_pos,
                layout.rows + 1,
                true,
            ) {
                let cursor_visual_row = dm.char_to_visual_row(cursor_pos);
                let total_visual = dm.total_visual_rows();
                if let Some(viewport) = self.window_viewport_mut(layout.window_id) {
                    viewport.update_visual(cursor_visual_row, 0, total_visual, gutter_width);
                }
            }
        }

        let motion = self.state.settings.motion;
        if let Some(window) = self.split_tree.drawable_window_mut(layout.window_id) {
            window
                .viewport
                .settle(&self.render_system.motion, &motion, first);
        }
    }

    fn sync_partner_scroll(&mut self, layouts: &[WindowLayout], soft_wrap: bool) {
        let Some(partner_window_id) = self.git_blame_partner_window_id() else {
            return;
        };
        let focused_window_id = self.split_tree.focused_window_id();
        let viewport_state = |window_id| {
            let layout = layouts
                .iter()
                .find(|layout| layout.window_id == window_id)?;
            let window = self.split_tree.get_window(window_id)?;
            let doc = self.document_manager.get_document(window.document_id)?;
            Some((
                self.window_content_width(window_id, doc, layout.cols),
                layout.rows,
                window.document_id,
                window.view_cursor(doc.buffer()),
                window.viewport.top_line(),
                window.viewport.top_visual_row(),
            ))
        };
        let Some((
            focused_width,
            focused_rows,
            focused_doc_id,
            focused_cursor,
            focused_top_line,
            focused_top_visual,
        )) = viewport_state(focused_window_id)
        else {
            return;
        };
        let Some((
            partner_width,
            partner_rows,
            partner_doc_id,
            partner_cursor,
            _,
            current_partner_top_visual,
        )) = viewport_state(partner_window_id)
        else {
            return;
        };

        let focused_map = self.resolve_display_map_cached(
            focused_doc_id,
            focused_width,
            focused_cursor,
            focused_rows + 1,
        );
        let top_line = if soft_wrap {
            focused_map
                .as_ref()
                .and_then(|map| {
                    map.get_visual_row(focused_top_visual)
                        .map(|row| row.logical_line)
                })
                .unwrap_or(focused_top_line)
        } else {
            focused_top_line
        };
        let partner_map = self.resolve_display_map_cached(
            partner_doc_id,
            partner_width,
            partner_cursor,
            partner_rows + 1,
        );
        let partner_top_visual = if soft_wrap {
            partner_map
                .as_ref()
                .map_or(top_line, |map| map.logical_to_first_visual(top_line))
        } else {
            current_partner_top_visual
        };
        if let Some(viewport) = self.window_viewport_mut(partner_window_id) {
            viewport.set_scroll_position(crate::viewport::ScrollPosition {
                top_line,
                top_visual_row: partner_top_visual,
                left_col: viewport.left_col(),
            });
        }
    }

    fn window_scroll_hint(
        &self,
        layout: &WindowLayout,
        has_display_map: bool,
    ) -> Option<(usize, usize, isize)> {
        let window = self.split_tree.drawable_window(layout.window_id)?;
        let vp = &window.viewport;
        let viewport_delta = if has_display_map {
            vp.top_visual_row().cast_signed() - vp.prev_top_visual_row().cast_signed()
        } else {
            vp.top_line().cast_signed() - vp.prev_top_line().cast_signed()
        };
        let terminal_delta = self
            .document_manager
            .get_document(window.document_id)
            .map_or(0, crate::document::Document::terminal_scroll);
        let delta = viewport_delta.saturating_add(terminal_delta);
        (delta != 0 && vp.left_col() == vp.prev_left_col() && layout.rows > 1)
            .then(|| (layout.row, layout.row + layout.rows - 1, delta))
    }

    fn display_map_for_window(
        &mut self,
        id: crate::split::window::WindowId,
        cols: usize,
        rows: usize,
    ) -> Option<std::sync::Arc<crate::wrap::DisplayMap>> {
        let window = self.split_tree.drawable_window(id)?;
        let doc = self.document_manager.get_document(window.document_id)?;
        let width = self.window_content_width(id, doc, cols);
        let cursor = paint_cursor(doc, window.view_cursor(doc.buffer()));
        self.resolve_display_map(window.document_id, id, width, cursor, rows + 1, true)
    }

    fn render_multi_window(&mut self, needs_clear: bool) -> Result<(), RiftError> {
        use crate::layer::LayerPriority;
        crate::perf_span!("render_multi_window", crate::perf::PerfFields::default());

        let size = self
            .term
            .get_size()
            .map_err(|e| RiftError::new(ErrorType::Internal, "TERM_SIZE", e.to_string()))?;
        let total_rows = size.rows as usize;
        let total_cols = size.cols as usize;
        let content_rows = total_rows.saturating_sub(1);
        let layouts = self.frame_layouts(content_rows, total_cols);
        let animating = self.split_frame.is_some();

        let window_maps: Vec<_> = layouts
            .iter()
            .map(|layout| self.display_map_for_window(layout.window_id, layout.cols, layout.rows))
            .collect();
        let focused_display_map = {
            let focused_id = self.split_tree.focused_window_id();
            if let Some(i) = layouts.iter().position(|l| l.window_id == focused_id) {
                window_maps[i].clone()
            } else {
                self.display_map_for_window(focused_id, total_cols, content_rows)
            }
        };

        let Self {
            document_manager,
            render_system,
            split_tree,
            ..
        } = self;

        if render_system.compositor.rows() != total_rows
            || render_system.compositor.cols() != total_cols
        {
            render_system.compositor.resize(total_rows, total_cols);
        }

        let resolvable_window_ids: std::collections::HashSet<_> = layouts
            .iter()
            .filter(|l| {
                split_tree
                    .drawable_window(l.window_id)
                    .is_some_and(|w| document_manager.get_document(w.document_id).is_some())
            })
            .map(|l| l.window_id)
            .collect();
        let window_set_changed = needs_clear
            || animating
            || resolvable_window_ids.len() != render_system.window_paint_caches.len()
            || !resolvable_window_ids
                .iter()
                .all(|id| render_system.window_paint_caches.contains_key(id));

        let content_layer = render_system
            .compositor
            .get_layer_mut(LayerPriority::CONTENT);
        if window_set_changed {
            content_layer.clear();
        }

        let focused_doc_id = split_tree.focused_window().document_id;
        let pass = WindowPass {
            needs_clear,
            window_set_changed,
            focused_doc_id,
        };
        let mut rendered_window_ids = std::collections::HashSet::new();
        let mut scroll_hints = std::mem::take(&mut self.render_system.scroll_hint_scratch);
        scroll_hints.clear();

        for (layout, display_map) in layouts.iter().zip(&window_maps) {
            if !window_set_changed && layout.col == 0 && layout.cols == total_cols {
                scroll_hints.extend(self.window_scroll_hint(layout, display_map.is_some()));
            }
            if self.render_window_layer(layout, display_map.as_deref(), pass) {
                rendered_window_ids.insert(layout.window_id);
            } else if animating {
                self.fill_vacated_window(layout);
            }
        }

        self.render_system
            .window_paint_caches
            .retain(|id, _| rendered_window_ids.contains(id));
        let result = self.render_focus_overlay(
            &layouts,
            content_rows,
            total_cols,
            focused_display_map.as_deref(),
            needs_clear,
            &scroll_hints,
        );
        self.render_system.scroll_hint_scratch = scroll_hints;
        result
    }
    fn fill_vacated_window(&mut self, layout: &WindowLayout) {
        let blank = crate::layer::Cell::empty().with_colors(
            self.state.settings.editor_fg(),
            self.state.settings.editor_bg(),
        );
        let layer = self
            .render_system
            .compositor
            .get_layer_mut(crate::layer::LayerPriority::CONTENT);
        for row in layout.row..layout.row + layout.rows {
            for col in layout.col..layout.col + layout.cols {
                layer.set_cell(row, col, blank);
            }
        }
    }

    fn render_window_layer(
        &mut self,
        layout: &WindowLayout,
        display_map: Option<&crate::wrap::DisplayMap>,
        pass: WindowPass,
    ) -> bool {
        let needs_clear = pass.needs_clear;
        let focused_doc_id = pass.focused_doc_id;
        let Self {
            document_manager,
            render_system,
            state,
            current_mode,
            input,
            split_tree,
            kind_registry,
            ..
        } = self;
        let Some(window) = split_tree.drawable_window(layout.window_id) else {
            return false;
        };
        let Some(doc) = document_manager.get_document_mut(window.document_id) else {
            return false;
        };
        doc.recompute_directory_highlights();

        let tab_width = doc.options().tab_width();
        let gutter_width = Self::line_number_gutter_width(doc, window.shows_numbers(doc));
        let (start_line, end_line, start_byte, end_byte) =
            Self::visible_span(paint_buffer(doc), &window.viewport, display_map);
        let syntax = paint_syntax(doc, start_byte..end_byte);
        let buffer = paint_buffer(doc);
        let annotations = paint_annotations(doc);
        let projected_search = doc
            .ghost_preview()
            .filter(|_| !state.search_matches.is_empty())
            .map(|ghost| ghost.project_search(&state.search_matches));
        let capture_names = doc
            .syntax
            .as_ref()
            .map(crate::syntax::Syntax::capture_names);
        let annotation_styles = annotations.presentation_spans(
            state.settings.syntax_colors(),
            Some(kind_registry),
            start_byte..end_byte,
        );
        let annotation_adornments = annotations.line_adornments(
            state.settings.syntax_colors(),
            Some(kind_registry),
            start_byte..end_byte,
            start_line..end_line,
            window.options.lsp_virtual_text(&state.settings),
            |b| buffer.line_index.get_line_at(buffer.byte_to_char(b)),
        );
        let annotation_inline = annotations.inline_adornments(
            state.settings.syntax_colors(),
            Some(kind_registry),
            start_byte..end_byte.saturating_add(1),
        );
        let annotation_concealed =
            Self::concealed_outside_cursor_line(buffer, annotations, start_byte..end_byte);

        let git_gutter_colors_data = git_gutter::git_gutter_render_colors(doc);

        let ctx = render::DrawContext {
            buf: buffer,
            viewport: &window.viewport,
            current_mode: *current_mode,
            pending_key: input.keys.last().copied(),
            pending_count: input.count,
            state,
            needs_clear,
            tab_width,
            intrinsic: render::IntrinsicLayers {
                syntax: syntax.highlights.as_deref(),
                capture_map: capture_names,
                injections: syntax.injections.as_deref(),
                ghost: doc.ghost_preview(),
                projected_search: projected_search.as_deref(),
                terminal_cells: doc
                    .terminal_cell_colors()
                    .filter(|colors| !colors.is_empty()),
            },
            git_gutter_colors: (!git_gutter_colors_data.is_empty())
                .then_some(&git_gutter_colors_data),
            annotation_styles: (!annotation_styles.is_empty()).then_some(&annotation_styles),
            annotation_adornments: (!annotation_adornments.is_empty())
                .then_some(&annotation_adornments),
            annotation_inline: (!annotation_inline.is_empty()).then_some(&annotation_inline),
            annotation_concealed: (!annotation_concealed.is_empty())
                .then_some(&annotation_concealed),
            show_line_numbers: window.shows_numbers(doc),
            display_map,
            gutter_width_override: Some(gutter_width),
            search_matches_override: if window.document_id == focused_doc_id {
                None
            } else {
                Some(&[])
            },
            syntax_generation: Self::syntax_generation(doc),
            annotations_revision: doc.annotations.revision(),
            kind_registry_generation: kind_registry.generation(),
        };

        Self::paint_window_layer(render_system, layout, &ctx, pass);
        true
    }

    fn active_gutter_cols(&self, doc_id: crate::document::DocumentId) -> usize {
        self.document_manager.get_document(doc_id).map_or(0, |doc| {
            self.window_gutter_width(self.split_tree.focused_window_id(), doc)
        })
    }

    pub(in crate::editor) fn window_gutter_width(
        &self,
        window: crate::split::window::WindowId,
        doc: &crate::document::Document,
    ) -> usize {
        let number = self.split_tree.drawable_window(window).map_or_else(
            || doc.options().show_line_numbers(),
            |window| window.shows_numbers(doc),
        );
        Self::line_number_gutter_width(doc, number)
    }

    pub(super) fn line_number_gutter_width(doc: &crate::document::Document, number: bool) -> usize {
        let lines = paint_buffer(doc).last_real_line() + 1;
        crate::state::State::doc_gutter_cols(number, lines)
    }

    fn concealed_outside_cursor_line(
        buffer: &TextBuffer,
        annotations: &crate::annotations::AnnotationStore,
        span: Range<usize>,
    ) -> Vec<(usize, usize)> {
        let cursor_line = buffer.get_line();
        annotations
            .concealed_ranges(span)
            .into_iter()
            .filter(|(s, _)| buffer.line_index.get_line_at(buffer.byte_to_char(*s)) != cursor_line)
            .collect()
    }

    fn syntax_generation(doc: &crate::document::Document) -> u64 {
        doc.syntax.as_ref().map_or(0, |s| {
            render::mix_generation(s.highlights_generation(), s.injection_generation())
        })
    }

    fn paint_window_layer(
        render_system: &mut crate::render::system::RenderSystem,
        layout: &WindowLayout,
        ctx: &render::DrawContext,
        pass: WindowPass,
    ) {
        use crate::layer::LayerPriority;

        let window_cache = render_system
            .window_paint_caches
            .entry(layout.window_id)
            .or_insert_with(|| crate::render::system::WindowPaintCache {
                frame: crate::paint::PaintFrame::new(0),
                blit_key: None,
                layout: layout.clone(),
            });
        if window_cache.layout != *layout || pass.window_set_changed {
            window_cache.blit_key = None;
            window_cache.layout = layout.clone();
        }

        let content_layer = render_system
            .compositor
            .get_layer_mut(LayerPriority::CONTENT);
        render::render_content_to_layer_offset(
            content_layer,
            ctx,
            layout.row,
            layout.col,
            &mut window_cache.frame,
            Some(&mut window_cache.blit_key),
        );
    }

    fn render_focus_overlay(
        &mut self,
        layouts: &[WindowLayout],
        content_rows: usize,
        total_cols: usize,
        focused_display_map: Option<&crate::wrap::DisplayMap>,
        needs_clear: bool,
        scroll_hints: &[crate::layer::ScrollHint],
    ) -> Result<(), RiftError> {
        use crate::layer::LayerPriority;

        let Self {
            document_manager,
            render_system,
            state,
            current_mode,
            term,
            input,
            split_tree,
            split_frame,
            ..
        } = self;
        let focused_id = split_tree.focused_window_id();
        let divider_fg = state
            .settings
            .syntax_colors()
            .and_then(|sc| sc.get_color("comment"))
            .or(state.settings.editor_fg());
        let content_layer = render_system
            .compositor
            .get_layer_mut(LayerPriority::CONTENT);
        render::render_dividers(
            content_layer,
            split_frame.as_ref().unwrap_or_else(|| split_tree.root()),
            content_rows,
            total_cols,
            divider_fg,
            state.settings.editor_bg(),
        );

        if layouts.len() > 1 {
            if let Some(fl) = layouts.iter().find(|l| l.window_id == focused_id) {
                let focused_border_fg = state
                    .settings
                    .editor_fg()
                    .or(Some(crate::color::Color::White));
                let content_layer = render_system
                    .compositor
                    .get_layer_mut(crate::layer::LayerPriority::CONTENT);
                render::highlight_focused_window_border(
                    content_layer,
                    fl,
                    content_rows,
                    total_cols,
                    focused_border_fg,
                    state.settings.editor_bg(),
                );
            }
        }

        let focused_layout = layouts.iter().find(|l| l.window_id == focused_id).cloned();

        let focused_window = split_tree.focused_window();
        let Some(focused_doc) = document_manager.get_document_mut(focused_window.document_id)
        else {
            return Ok(());
        };

        let (row_off, col_off) = focused_layout.as_ref().map_or((0, 0), |l| (l.row, l.col));

        let focused_tab_width = focused_doc.options().tab_width();

        let focused_vp = &split_tree.focused_window().viewport;
        let render_state = render::RenderState {
            buf: paint_buffer(focused_doc),
            state,
            current_mode: *current_mode,
            pending_key: input.keys.last().copied(),
            pending_count: input.count,
            needs_clear,
            tab_width: focused_tab_width,
            intrinsic: render::IntrinsicLayers {
                ghost: focused_doc.ghost_preview(),
                terminal_cells: focused_doc
                    .terminal_cell_colors()
                    .filter(|colors| !colors.is_empty()),
                ..render::IntrinsicLayers::default()
            },
            skip_content: true,
            cursor_row_offset: row_off,
            cursor_col_offset: col_off,
            cursor_viewport: Some(focused_vp),
            terminal_cursor: focused_doc.terminal_cursor(),
            git_gutter_colors: None,
            annotation_styles: None,
            annotation_adornments: None,
            annotation_inline: None,
            annotation_concealed: None,
            show_line_numbers: focused_window.shows_numbers(focused_doc),
            display_map: focused_display_map,
            scroll_hints,
            syntax_generation: 0,
            annotations_revision: 0,
            kind_registry_generation: 0,
        };

        let _ = render_system.render(term, &render_state)?;

        Ok(())
    }

    fn render_annotation_tooltip(&mut self, cursor_row: usize) {
        use crate::color::Color;
        use crate::floating_window::{FloatingWindow, WindowPosition, WindowStyle};
        use crate::layer::{Cell, LayerPriority};
        const MAX_WIDTH: usize = 80;
        const MAX_TIP_LINES: usize = 6;
        crate::perf_span!(
            "render_annotation_tooltip",
            crate::perf::PerfFields::default()
        );

        let kind_registry = &self.kind_registry;
        let include_lsp = self
            .split_tree
            .focused_window()
            .options
            .diagnostic_tooltip(&self.state.settings);
        let (tip, affordance) = self
            .document_manager
            .get_document_mut(self.active_document_id())
            .map_or((None, None), |doc| {
                let cursor = doc.buffer().cursor();
                let line = doc.buffer().line_index.get_line_at(cursor);
                let cursor_byte = doc.buffer().char_to_byte(cursor);
                let line_of = |b: usize| {
                    doc.buffer()
                        .line_index
                        .get_line_at(doc.buffer().byte_to_char(b))
                };
                let tip = doc
                    .annotations
                    .tooltip_at(cursor_byte, Some(kind_registry), include_lsp)
                    .or_else(|| {
                        doc.annotations.tooltip_at_line(
                            line,
                            Some(kind_registry),
                            include_lsp,
                            line_of,
                        )
                    })
                    .map(std::string::ToString::to_string);
                let affordance = doc
                    .annotations
                    .interactive_at(cursor_byte)
                    .or_else(|| doc.annotations.interactive_at_line(line))
                    .and_then(|a| a.affordance_line("Enter"));
                (tip, affordance)
            });

        self.render_system
            .compositor
            .clear_layer(LayerPriority::ANNOTATION_TOOLTIP);
        if tip.is_none() && affordance.is_none() {
            return;
        }

        let layer = self
            .render_system
            .compositor
            .get_layer_mut(LayerPriority::ANNOTATION_TOOLTIP);
        let screen_rows = layer.rows();
        let wrap_width = MAX_WIDTH.min(layer.cols().saturating_sub(4)).max(1);
        let mut rows: Vec<Vec<Cell>> = Vec::new();
        if let Some(tip) = &tip {
            for line in render::wrap_text(tip, wrap_width)
                .into_iter()
                .take(MAX_TIP_LINES)
            {
                rows.push(
                    line.chars()
                        .map(|c| Cell::from_char(c).with_colors(Some(Color::White), None))
                        .collect(),
                );
            }
        }
        if let Some(affordance) = &affordance {
            rows.push(
                affordance
                    .chars()
                    .take(wrap_width)
                    .map(|c| Cell::from_char(c).with_colors(Some(Color::Cyan), None))
                    .collect(),
            );
        }
        let width = rows.iter().map(std::vec::Vec::len).max().unwrap_or(0) + 2;
        let height = rows.len() + 2;
        let position = if cursor_row + height + 1 >= screen_rows {
            WindowPosition::Top
        } else {
            WindowPosition::Bottom
        };
        let foreground = self.state.settings.editor_fg();
        let background = self.state.settings.editor_bg();
        let window = FloatingWindow::with_style(
            position,
            width,
            height,
            WindowStyle::new()
                .with_border(true)
                .with_reverse_video(false)
                .with_fg(foreground.unwrap_or(Color::White))
                .with_bg(background.unwrap_or(Color::Black)),
        );
        window.render_cells(layer, &rows);
    }

    fn render_explorer_diff_tooltip(&mut self) {
        use crate::color::Color;
        use crate::floating_window::{FloatingWindow, WindowPosition, WindowStyle};
        use crate::layer::{Cell, LayerPriority};
        const MAX_WIDTH: usize = 52;
        crate::perf_span!(
            "render_explorer_diff_tooltip",
            crate::perf::PerfFields::default()
        );

        let doc_id = self.active_document_id();
        let is_dir = self
            .document_manager
            .get_document(doc_id)
            .is_some_and(super::super::document::Document::is_directory);

        if !is_dir {
            self.render_system
                .compositor
                .clear_layer(LayerPriority::EXPLORER_DIFF);
            return;
        }

        let diff = self
            .document_manager
            .get_document(doc_id)
            .map_or_default(super::super::document::Document::parse_directory_diff);

        if diff.is_empty() {
            self.render_system
                .compositor
                .clear_layer(LayerPriority::EXPLORER_DIFF);
            return;
        }

        let mut rows: Vec<Vec<Cell>> = Vec::new();

        for (old_path, new_name) in &diff.renames {
            let old_name = old_path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
            let text = format!("~ {old_name} -> {new_name}");
            let row: Vec<Cell> = text
                .chars()
                .take(MAX_WIDTH)
                .map(|c| Cell::from_char(c).with_colors(Some(Color::Yellow), None))
                .collect();
            rows.push(row);
        }
        for entry in &diff.transfers {
            let source = entry
                .source
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            let operation = match entry.kind {
                crate::document::TransferKind::Copy => "copy",
                crate::document::TransferKind::Move => "move",
            };
            let text = format!("{operation} {source} -> {}", entry.name);
            let row = text
                .chars()
                .take(MAX_WIDTH)
                .map(|c| Cell::from_char(c).with_colors(Some(Color::Yellow), None))
                .collect();
            rows.push(row);
        }
        for path in &diff.deletes {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
            let text = format!("- {name}");
            let row: Vec<Cell> = text
                .chars()
                .take(MAX_WIDTH)
                .map(|c| Cell::from_char(c).with_colors(Some(Color::Red), None))
                .collect();
            rows.push(row);
        }
        for name in &diff.creates {
            let text = format!("+ {name}");
            let row: Vec<Cell> = text
                .chars()
                .take(MAX_WIDTH)
                .map(|c| Cell::from_char(c).with_colors(Some(Color::Green), None))
                .collect();
            rows.push(row);
        }

        let foreground = self.state.settings.editor_fg();
        let background = self.state.settings.editor_bg();

        let window = FloatingWindow::with_style(
            WindowPosition::Top,
            MAX_WIDTH + 2,
            rows.len() + 2,
            WindowStyle::new()
                .with_border(true)
                .with_reverse_video(false)
                .with_fg(foreground.unwrap_or(Color::White))
                .with_bg(background.unwrap_or(Color::Black)),
        );

        let layer = self
            .render_system
            .compositor
            .get_layer_mut(LayerPriority::EXPLORER_DIFF);
        layer.clear();
        window.render_cells(layer, &rows);
    }
}

pub(crate) fn combine_char_edits(
    edits: &[crate::buffer::CharEdit],
) -> Option<crate::buffer::CharEdit> {
    let first = *edits.first()?;
    if edits.len() == 1 {
        return Some(first);
    }

    let mut left = first.pos;
    let mut right_orig = first.pos + first.del;
    let mut right_cur = first.pos + first.ins;

    for e in &edits[1..] {
        if e.pos > right_cur || e.pos + e.del < left {
            return None;
        }
        if e.pos < left {
            left = e.pos;
        }
        right_orig += (e.pos + e.del).saturating_sub(right_cur);
        right_cur = e.pos + e.ins + right_cur.saturating_sub(e.pos + e.del);
    }

    Some(crate::buffer::CharEdit {
        pos: left,
        del: right_orig - left,
        ins: right_cur - left,
    })
}

#[cfg(test)]
#[path = "combine_char_edits_tests.rs"]
mod combine_char_edits_tests;
