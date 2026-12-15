//! Floats opened by plugins with `rift.ui.float`. Several can be open at once;
//! each is placed and sized by its plugin, and later floats draw on top.
//! The newest float with `focus` takes Esc and the scroll keys.
use super::popup::{box_style, draw_titled};
use super::{FloatingWindow, WindowPosition};
use unicode_width::UnicodeWidthStr;

/// Smallest outer size: a border on each side around one cell.
pub(crate) const MIN_SIZE: usize = 3;

/// What a plugin asked a float to show. Sizes include the border.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FloatSpec {
    pub(crate) title: String,
    pub(crate) lines: Vec<String>,
    /// Top screen row, 0-based; centered when `None`.
    pub(crate) row: Option<usize>,
    /// Left screen column, 0-based; centered when `None`.
    pub(crate) col: Option<usize>,
    /// Outer width; fits the lines when `None`.
    pub(crate) width: Option<usize>,
    /// Outer height; fits the lines when `None`.
    pub(crate) height: Option<usize>,
    /// Whether the float takes Esc and the scroll keys.
    pub(crate) focus: bool,
}

struct Open {
    id: u64,
    spec: FloatSpec,
    scroll: usize,
    visible_lines: usize,
}

#[derive(Default)]
pub(crate) struct FloatStack {
    floats: Vec<Open>,
    /// Set when a float opened, changed or closed since the last paint.
    changed: bool,
}

impl FloatStack {
    /// Open float `id`, or replace what an open one shows.
    pub(crate) fn open(&mut self, id: u64, spec: FloatSpec) {
        if let Some(open) = self.floats.iter_mut().find(|open| open.id == id) {
            open.spec = spec;
        } else {
            self.floats.push(Open {
                id,
                spec,
                scroll: 0,
                visible_lines: 0,
            });
        }
        self.changed = true;
    }

    pub(crate) fn close(&mut self, id: u64) -> bool {
        let before = self.floats.len();
        self.floats.retain(|open| open.id != id);
        let closed = self.floats.len() != before;
        self.changed |= closed;
        closed
    }

    /// The newest float that takes keys.
    pub(crate) fn focused(&self) -> Option<u64> {
        self.floats
            .iter()
            .rev()
            .find(|open| open.spec.focus)
            .map(|open| open.id)
    }

    pub(crate) fn scroll(&mut self, id: u64, delta: isize) {
        if let Some(open) = self.floats.iter_mut().find(|open| open.id == id) {
            let max = open
                .spec
                .lines
                .len()
                .saturating_sub(open.visible_lines.max(1));
            open.scroll = open.scroll.saturating_add_signed(delta).min(max);
            self.changed = true;
        }
    }

    /// Whether the float layer must be painted this frame.
    pub(crate) fn needs_paint(&self) -> bool {
        self.changed || !self.floats.is_empty()
    }

    /// Draw every float into `layer`, oldest first, so newer ones cover older.
    pub(crate) fn render_into(
        &mut self,
        layer: &mut crate::layer::Layer,
        fg: Option<crate::color::Color>,
        bg: Option<crate::color::Color>,
    ) {
        self.changed = false;
        layer.clear();
        for open in &mut self.floats {
            Self::draw(open, layer, (fg, bg));
        }
    }

    fn draw(
        open: &mut Open,
        layer: &mut crate::layer::Layer,
        colors: (Option<crate::color::Color>, Option<crate::color::Color>),
    ) {
        // The bottom row is the status line; floats stay above it.
        let rows = layer.rows().saturating_sub(1);
        let cols = layer.cols();
        if rows < MIN_SIZE || cols < MIN_SIZE {
            return;
        }
        let spec = &open.spec;
        let total = spec.lines.len();
        let natural_width = spec
            .lines
            .iter()
            .map(|line| UnicodeWidthStr::width(line.as_str()))
            .chain(std::iter::once(
                UnicodeWidthStr::width(spec.title.as_str()) + 2,
            ))
            .max()
            .unwrap_or(0)
            + 2;
        let width = spec.width.unwrap_or(natural_width).clamp(MIN_SIZE, cols);
        let height = spec.height.unwrap_or(total + 2).clamp(MIN_SIZE, rows);
        let content_h = height - 2;
        open.visible_lines = content_h;
        open.scroll = open.scroll.min(total.saturating_sub(content_h));

        let row = spec.row.unwrap_or((rows - height) / 2).min(rows - height);
        let col = spec.col.unwrap_or((cols - width) / 2).min(cols - width);
        let window = FloatingWindow::with_style(
            WindowPosition::Absolute {
                row: u16::try_from(row).unwrap_or(u16::MAX),
                col: u16::try_from(col).unwrap_or(u16::MAX),
            },
            width,
            height,
            box_style(colors.0, colors.1),
        );
        let title = if total > content_h {
            format!(
                " {} [{}/{}] ",
                spec.title,
                (open.scroll + content_h).min(total),
                total
            )
        } else if spec.title.is_empty() {
            String::new()
        } else {
            format!(" {} ", spec.title)
        };
        let lines: Vec<Vec<char>> = spec
            .lines
            .iter()
            .skip(open.scroll)
            .take(content_h)
            .map(|line| line.chars().collect())
            .collect();
        draw_titled(layer, &window, width, &title, &lines, colors);
    }
}

#[cfg(test)]
#[path = "plugin_float_tests.rs"]
mod tests;
