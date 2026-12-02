//! Status bar management: renders and formats the editor status bar from
//! editor state; never influences behavior or consumes input/commands.

use crate::character::Character;
use crate::color::Color;
use crate::key::notation::format_key;
use crate::key::Key;
use crate::layer::{Cell, Layer};
use crate::mode::Mode;

use crate::render::{CursorInfo, StatusDrawState};

/// First `max_chars` characters of `s` (never splits a multi-byte char).
fn char_safe_prefix(s: &str, max_chars: usize) -> &str {
    s.char_indices()
        .nth(max_chars)
        .and_then(|(idx, _)| s.get(..idx))
        .unwrap_or(s)
}

/// Last `max_chars` characters of `s` (never splits a multi-byte char).
fn char_safe_suffix(s: &str, max_chars: usize) -> &str {
    let char_count = s.chars().count();
    let skip = char_count.saturating_sub(max_chars);
    s.char_indices()
        .nth(skip)
        .and_then(|(idx, _)| s.get(idx..))
        .unwrap_or(s)
}

#[cfg(feature = "plugins")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PluginStatusPlace {
    Left,
    Right,
}

#[cfg(feature = "plugins")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PluginStatusItem {
    pub(crate) place: PluginStatusPlace,
    pub(crate) text: String,
    pub(crate) style: crate::layer::CellStyle,
}

/// Status bar renderer
pub(crate) struct StatusBar;

impl StatusBar {
    /// Format mode name for display
    #[must_use]
    const fn format_mode(mode: Mode) -> &'static str {
        match mode {
            Mode::Normal => modes::NORMAL,
            Mode::Insert => modes::INSERT,
            Mode::Command => modes::COMMAND,
            Mode::Search => modes::SEARCH,
            Mode::Rename => modes::RENAME,
            Mode::OperatorPending => modes::OPERATOR_PENDING,
            Mode::Replace => modes::REPLACE,
            Mode::Visual => modes::VISUAL,
            Mode::VisualLine => modes::VISUAL_LINE,
            Mode::VisualBlock => modes::VISUAL_BLOCK,
        }
    }

    /// Format debug information string
    fn format_debug_info_from_state(
        file_name: &str,
        cursor: &CursorInfo,
        total_lines: usize,
        last_keypress: Option<Key>,
    ) -> String {
        let mut parts = Vec::new();
        if let Some(key) = last_keypress {
            parts.push(format!("Last: {}", format_key(key)));
        }
        parts.push(format!("Pos: {}:{}", cursor.row + 1, cursor.col + 1));
        parts.push(format!("Lines: {total_lines}"));
        parts.push(format!("File: {file_name}"));
        parts.join(" | ")
    }

    /// Render status into the caller-owned scratch frame.
    pub(crate) fn render_to_layer(
        layer: &mut Layer,
        state: &StatusDrawState,
        frame: &mut crate::paint::PaintFrame,
    ) {
        frame.reset(layer.rows());
        Self::render_to_paint_frame(frame, layer.rows(), state);
        crate::paint::rasterize(frame, layer);
    }

    /// Builds the status bar's `PaintFrame`; `render_to_layer` rasterizes it.
    fn render_to_paint_frame(
        frame: &mut crate::paint::PaintFrame,
        layer_rows: usize,
        state: &StatusDrawState,
    ) {
        let status_row = layer_rows.saturating_sub(1);
        let visible_cols = state.cols;

        if !state.status_line.show_status_line {
            for col in 0..visible_cols {
                frame.set_cell(status_row, col, Cell::new(Character::from(' ')));
            }
            return;
        }

        let (fg, bg) = if state.status_line.reverse_video {
            (
                state.editor_bg.or(Some(Color::Black)),
                state.editor_fg.or(Some(Color::White)),
            )
        } else {
            (state.editor_fg, state.editor_bg)
        };

        let mode_str = Self::format_mode(state.mode);

        let mut col = 0;

        frame.write_str_colored(status_row, col, mode_str, fg, bg);
        col += mode_str.len();

        if state.is_remote {
            let remote_str = " [R]";
            frame.write_str_colored(status_row, col, remote_str, fg, bg);
            col += remote_str.len();
        }

        if state.pending_count > 0 {
            let count_str = format!(" {}", state.pending_count);
            frame.write_str_colored(status_row, col, &count_str, fg, bg);
            col += count_str.len();
        }

        if let Some(key) = state.pending_key {
            let pending_str = format!(" [{}]", format_key(key));
            frame.write_str_colored(status_row, col, &pending_str, fg, bg);
            col += pending_str.len();
        }

        col = Self::write_search_segment(frame, status_row, col, state, fg, bg);
        col = Self::write_lsp_segment(frame, status_row, col, state, fg, bg);
        #[cfg(feature = "plugins")]
        {
            col = Self::write_plugin_left(frame, status_row, col, visible_cols, state, fg, bg);
        }

        #[cfg(feature = "plugins")]
        let body_end = Self::plugin_right_start(col, visible_cols, state);
        #[cfg(not(feature = "plugins"))]
        let body_end = visible_cols;

        col = Self::write_tail_segment(frame, status_row, col, body_end, state, fg, bg);

        while col < body_end {
            frame.set_cell(
                status_row,
                col,
                crate::layer::Cell::new(Character::from(' ')).with_colors(fg, bg),
            );
            col += 1;
        }
        #[cfg(feature = "plugins")]
        Self::write_plugin_right(frame, status_row, body_end, visible_cols, state, fg, bg);
    }

    #[cfg(feature = "plugins")]
    fn write_plugin_text(
        frame: &mut crate::paint::PaintFrame,
        status_row: usize,
        mut col: usize,
        limit: usize,
        item: &PluginStatusItem,
        fg: Option<Color>,
        bg: Option<Color>,
    ) -> usize {
        for ch in item.text.chars() {
            if col >= limit {
                break;
            }
            frame.set_cell(
                status_row,
                col,
                Cell::from_char(ch)
                    .with_colors(item.style.fg.or(fg), item.style.bg.or(bg))
                    .with_attrs(item.style.attrs),
            );
            col += 1;
        }
        col
    }

    #[cfg(feature = "plugins")]
    fn write_plugin_left(
        frame: &mut crate::paint::PaintFrame,
        status_row: usize,
        mut col: usize,
        limit: usize,
        state: &StatusDrawState,
        fg: Option<Color>,
        bg: Option<Color>,
    ) -> usize {
        for item in state
            .plugin_items
            .iter()
            .filter(|item| item.place == PluginStatusPlace::Left)
        {
            if col >= limit {
                break;
            }
            frame.set_cell(
                status_row,
                col,
                Cell::new(Character::from(' ')).with_colors(fg, bg),
            );
            col = Self::write_plugin_text(frame, status_row, col + 1, limit, item, fg, bg);
        }
        col
    }

    #[cfg(feature = "plugins")]
    fn plugin_right_start(col: usize, visible_cols: usize, state: &StatusDrawState) -> usize {
        let wanted: usize = state
            .plugin_items
            .iter()
            .filter(|item| item.place == PluginStatusPlace::Right)
            .map(|item| item.text.chars().count() + 1)
            .sum();
        visible_cols - wanted.min(visible_cols.saturating_sub(col))
    }

    #[cfg(feature = "plugins")]
    fn write_plugin_right(
        frame: &mut crate::paint::PaintFrame,
        status_row: usize,
        floor: usize,
        visible_cols: usize,
        state: &StatusDrawState,
        fg: Option<Color>,
        bg: Option<Color>,
    ) {
        let mut end = visible_cols;
        for item in state
            .plugin_items
            .iter()
            .filter(|item| item.place == PluginStatusPlace::Right)
        {
            let width = item.text.chars().count() + 1;
            if end < floor + width {
                break;
            }
            let start = end - width;
            frame.set_cell(
                status_row,
                start,
                Cell::new(Character::from(' ')).with_colors(fg, bg),
            );
            Self::write_plugin_text(frame, status_row, start + 1, end, item, fg, bg);
            end = start;
        }
    }

    fn write_search_segment(
        frame: &mut crate::paint::PaintFrame,
        status_row: usize,
        mut col: usize,
        state: &StatusDrawState,
        fg: Option<Color>,
        bg: Option<Color>,
    ) -> usize {
        if let Some(query) = &state.search_query {
            if !query.is_empty() {
                frame.set_cell(
                    status_row,
                    col,
                    Cell::new(Character::from(' ')).with_colors(fg, bg),
                );
                col += 1;

                frame.write_str_colored(
                    status_row,
                    col,
                    query,
                    Some(Color::Black),
                    Some(Color::Yellow),
                );
                col += query.len();

                if state.search_total_matches > 0 {
                    let match_text = state.search_match_index.map_or_else(
                        || format!(" ?/{}", state.search_total_matches),
                        |idx| format!(" {}/{}", idx, state.search_total_matches),
                    );
                    frame.write_str_colored(status_row, col, &match_text, fg, bg);
                    col += match_text.len();
                }
            }
        }
        col
    }

    fn write_lsp_segment(
        frame: &mut crate::paint::PaintFrame,
        status_row: usize,
        mut col: usize,
        state: &StatusDrawState,
        fg: Option<Color>,
        bg: Option<Color>,
    ) -> usize {
        if let Some(lsp) = &state.lsp_status {
            if !lsp.is_empty() {
                frame.set_cell(
                    status_row,
                    col,
                    Cell::new(Character::from(' ')).with_colors(fg, bg),
                );
                col += 1;
                let lsp_color = if lsp.contains('E') {
                    state.lsp_error_color.or(Some(Color::Red))
                } else if lsp.contains('W') {
                    state.lsp_warn_color.or(Some(Color::Yellow))
                } else {
                    state.lsp_ok_color.or(Some(Color::Cyan))
                };
                frame.write_str_colored(status_row, col, lsp, lsp_color, bg);
                col += lsp.len();
            }
        }
        col
    }

    fn write_tail_segment(
        frame: &mut crate::paint::PaintFrame,
        status_row: usize,
        mut col: usize,
        visible_cols: usize,
        state: &StatusDrawState,
        fg: Option<Color>,
        bg: Option<Color>,
    ) -> usize {
        let used_cols = col;
        let available_cols = visible_cols.saturating_sub(used_cols);

        if state.debug_mode {
            let debug_str = Self::format_debug_info_from_state(
                &state.file_name,
                &state.cursor,
                state.total_lines,
                state.last_keypress,
            );
            if !debug_str.is_empty() {
                let padded_cols = available_cols.saturating_sub(1);
                let truncated = if debug_str.len() <= padded_cols {
                    debug_str
                } else if padded_cols > 3 {
                    format!(
                        "{}...",
                        char_safe_prefix(&debug_str, padded_cols.saturating_sub(3))
                    )
                } else {
                    String::new()
                };

                let spacing = padded_cols.saturating_sub(truncated.len());
                for _ in 0..spacing {
                    frame.set_cell(
                        status_row,
                        col,
                        crate::layer::Cell::new(Character::from(' ')).with_colors(fg, bg),
                    );
                    col += 1;
                }
                frame.write_str_colored(status_row, col, &truncated, fg, bg);
                col += truncated.len();
            }
        } else if state.status_line.segments.show_filename {
            let display_name = if state.is_dirty && state.status_line.segments.show_dirty_indicator
            {
                format!("{}*", state.file_name)
            } else {
                state.file_name.clone()
            };

            if display_name.len() <= available_cols {
                let spacing = available_cols.saturating_sub(display_name.len() + 1);
                for _ in 0..spacing {
                    frame.set_cell(
                        status_row,
                        col,
                        crate::layer::Cell::new(Character::from(' ')).with_colors(fg, bg),
                    );
                    col += 1;
                }
                frame.write_str_colored(status_row, col, &display_name, fg, bg);
                col += display_name.len();
            } else if available_cols > 3 {
                let truncated =
                    format!("...{}", char_safe_suffix(&display_name, available_cols - 3));
                let spacing = available_cols.saturating_sub(truncated.len());
                for _ in 0..spacing {
                    frame.set_cell(
                        status_row,
                        col,
                        crate::layer::Cell::new(Character::from(' ')).with_colors(fg, bg),
                    );
                    col += 1;
                }
                frame.write_str_colored(status_row, col, &truncated, fg, bg);
                col += truncated.len();
            }
        }
        col
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

mod modes {
    pub(super) const NORMAL: &str = "NORMAL";
    pub(super) const INSERT: &str = "INSERT";
    pub(super) const COMMAND: &str = "COMMAND";
    pub(super) const SEARCH: &str = "SEARCH";
    pub(super) const RENAME: &str = "RENAME";
    pub(super) const OPERATOR_PENDING: &str = "OPERATOR_PENDING";
    pub(super) const REPLACE: &str = "REPLACE";
    pub(super) const VISUAL: &str = "VISUAL";
    pub(super) const VISUAL_LINE: &str = "VISUAL_LINE";
    pub(super) const VISUAL_BLOCK: &str = "VISUAL_BLOCK";
}
