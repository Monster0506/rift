use super::{alacritty_color_to_rift, Process, TerminalLive};
use crate::color::Color;
use crate::layer::CellAttrs;
use alacritty_terminal::grid::{Dimensions as _, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::TermMode;

const SPACERS: Flags = Flags::WIDE_CHAR_SPACER.union(Flags::LEADING_WIDE_CHAR_SPACER);
const VISIBLE_ON_BLANK: Flags = Flags::INVERSE
    .union(Flags::ALL_UNDERLINES)
    .union(Flags::STRIKEOUT);

#[derive(Debug, Clone, Copy)]
pub(crate) struct TermCounters {
    pub(crate) history: usize,
    pub(crate) total_scrolled: u64,
    pub(crate) epoch: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct TermInfo {
    pub(crate) rows: usize,
    pub(crate) cols: usize,
    pub(crate) history: usize,
    pub(crate) history_limit: usize,
    pub(crate) cursor: (usize, usize),
    pub(crate) alt_screen: bool,
    pub(crate) counters: TermCounters,
    pub(crate) process: Process,
}

impl TermInfo {
    #[must_use]
    pub(crate) const fn lines(&self) -> usize {
        self.history + self.rows
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TermSpan {
    pub(crate) start: usize,
    pub(crate) stop: usize,
    pub(crate) fg: Option<Color>,
    pub(crate) bg: Option<Color>,
    pub(crate) attrs: CellAttrs,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TermRow {
    pub(crate) text: String,
    pub(crate) wrapped: bool,
    pub(crate) spans: Vec<TermSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TermReadError {
    OutOfRange { first: i64, last: i64, lines: usize },
    TooMany { rows: usize, limit: usize },
}

impl std::fmt::Display for TermReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutOfRange { first, last, lines } => {
                write!(
                    f,
                    "lines {first}..{last} out of range: terminal has {lines} lines"
                )
            }
            Self::TooMany { rows, limit } => {
                write!(f, "lines requested {rows} rows, the limit is {limit}")
            }
        }
    }
}

fn is_blank_tail(cell: &Cell) -> bool {
    cell.c == ' '
        && !cell.flags.intersects(VISIBLE_ON_BLANK)
        && alacritty_color_to_rift(cell.bg).is_none()
}

fn cell_bytes(cell: &Cell) -> usize {
    cell.c.len_utf8()
        + cell
            .zerowidth()
            .map_or(0, |marks| marks.iter().map(|mark| mark.len_utf8()).sum())
}

fn cell_attrs(flags: Flags) -> CellAttrs {
    let mut attrs = CellAttrs::default();
    for (set, attr) in [
        (flags.contains(Flags::BOLD), CellAttrs::BOLD),
        (flags.contains(Flags::ITALIC), CellAttrs::ITALIC),
        (
            flags.intersects(Flags::ALL_UNDERLINES),
            CellAttrs::UNDERLINE,
        ),
        (flags.contains(Flags::STRIKEOUT), CellAttrs::STRIKE),
        (flags.contains(Flags::INVERSE), CellAttrs::REVERSE),
    ] {
        if set {
            attrs = attrs.union(attr);
        }
    }
    attrs
}

struct Run {
    start: usize,
    fg: Option<Color>,
    bg: Option<Color>,
    attrs: CellAttrs,
}

impl Run {
    fn of(start: usize, cell: &Cell) -> Self {
        Self {
            start,
            fg: alacritty_color_to_rift(cell.fg),
            bg: alacritty_color_to_rift(cell.bg),
            attrs: cell_attrs(cell.flags),
        }
    }

    fn matches(&self, cell: &Cell) -> bool {
        self.fg == alacritty_color_to_rift(cell.fg)
            && self.bg == alacritty_color_to_rift(cell.bg)
            && self.attrs == cell_attrs(cell.flags)
    }

    fn is_plain(&self) -> bool {
        self.fg.is_none() && self.bg.is_none() && self.attrs.is_empty()
    }

    fn close(self, stop: usize, spans: &mut Vec<TermSpan>) {
        if !self.is_plain() && stop > self.start {
            spans.push(TermSpan {
                start: self.start,
                stop,
                fg: self.fg,
                bg: self.bg,
                attrs: self.attrs,
            });
        }
    }
}

fn read_row(grid: &Grid<Cell>, line: Line, keep: usize) -> TermRow {
    let cols = grid.columns();
    let row = &grid[line];
    let mut end = cols;
    while end > keep && end > 0 && is_blank_tail(&row[Column(end - 1)]) {
        end -= 1;
    }
    let mut text = String::with_capacity(end);
    let mut spans = Vec::new();
    let mut run: Option<Run> = None;
    for index in 0..end {
        let cell = &row[Column(index)];
        if cell.flags.intersects(SPACERS) {
            continue;
        }
        if !run.as_ref().is_some_and(|run| run.matches(cell)) {
            if let Some(previous) = run.take() {
                previous.close(text.len(), &mut spans);
            }
            run = Some(Run::of(text.len(), cell));
        }
        text.push(cell.c);
        if let Some(marks) = cell.zerowidth() {
            text.extend(marks.iter().copied());
        }
    }
    if let Some(last) = run {
        last.close(text.len(), &mut spans);
    }
    let wrapped = cols > 0 && row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
    TermRow {
        text,
        wrapped,
        spans,
    }
}

impl TerminalLive {
    #[must_use]
    pub(crate) fn counters(&self) -> TermCounters {
        let term = self.term.lock();
        self.counters_locked(term.grid().history_size())
    }

    fn counters_locked(&self, history: usize) -> TermCounters {
        TermCounters {
            history,
            total_scrolled: self
                .meter
                .scrolled
                .load(std::sync::atomic::Ordering::Relaxed),
            epoch: self.meter.epoch.load(std::sync::atomic::Ordering::Relaxed),
        }
    }

    #[must_use]
    pub(crate) fn info(&self) -> TermInfo {
        let term = self.term.lock();
        let grid = term.grid();
        let history = grid.history_size();
        let rows = grid.screen_lines();
        let cols = grid.columns();
        let point = grid.cursor.point;
        let line = usize::try_from(point.line.0)
            .unwrap_or(0)
            .min(rows.saturating_sub(1));
        let cell_col = point.column.0.min(cols.saturating_sub(1));
        let row = &grid[Line(i32::try_from(line).unwrap_or(i32::MAX))];
        let byte_col = (0..cell_col)
            .map(|index| &row[Column(index)])
            .filter(|cell| !cell.flags.intersects(SPACERS))
            .map(cell_bytes)
            .sum();
        TermInfo {
            rows,
            cols,
            history,
            history_limit: self.history_limit,
            cursor: (history + line + 1, byte_col),
            alt_screen: term.mode().contains(TermMode::ALT_SCREEN),
            counters: self.counters_locked(history),
            process: self.meter.process(),
        }
    }

    pub(crate) fn lines(
        &self,
        first: i64,
        last: Option<i64>,
        limit: usize,
    ) -> Result<Vec<TermRow>, TermReadError> {
        let term = self.term.lock();
        let grid = term.grid();
        let history = grid.history_size();
        let total = history + grid.screen_lines();
        let count = i64::try_from(total).unwrap_or(i64::MAX);
        let last = match last.unwrap_or(-1) {
            last if last < 0 => count + last + 1,
            last => last,
        };
        let first = if first < 0 { count + first + 1 } else { first };
        if first < 1 || last > count || first > last + 1 {
            return Err(TermReadError::OutOfRange {
                first,
                last,
                lines: total,
            });
        }
        let rows = usize::try_from(last - first + 1).unwrap_or(0);
        if rows > limit {
            return Err(TermReadError::TooMany { rows, limit });
        }
        let cursor_line = grid.cursor.point.line.0;
        let cursor_keep = grid.cursor.point.column.0;
        let top = i64::try_from(history).unwrap_or(i64::MAX);
        Ok((first..=last)
            .map(|row| {
                let line = i32::try_from(row - 1 - top).unwrap_or(i32::MAX);
                let keep = if line == cursor_line { cursor_keep } else { 0 };
                read_row(grid, Line(line), keep)
            })
            .collect())
    }
}
