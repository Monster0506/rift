use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty::{self, Options, Shell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
#[cfg(feature = "plugins")]
use std::sync::{Mutex, PoisonError};

mod pty_loop;
#[cfg(feature = "plugins")]
mod reads;

#[cfg(feature = "plugins")]
pub(crate) use reads::{TermInfo, TermRow};

pub(crate) const DEFAULT_HISTORY_LIMIT: usize = 10_000;

#[derive(Debug, Clone, Default)]
pub(crate) struct TerminalSpec {
    pub(crate) program: Option<String>,
    pub(crate) args: Vec<String>,
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) env: Vec<(String, String)>,
    pub(crate) history: Option<usize>,
}

impl TerminalSpec {
    pub(crate) fn shell(program: Option<String>) -> Self {
        Self {
            program,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum TerminalEvent {
    Title,
    Wakeup,
    ChildExit(Option<i32>),
}

#[derive(Clone)]
struct TerminalListener(mpsc::Sender<TerminalEvent>);

impl EventListener for TerminalListener {
    fn send_event(&self, event: Event) {
        if matches!(event, Event::Title(_)) {
            let _ = self.0.send(TerminalEvent::Title);
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TermDims {
    rows: usize,
    cols: usize,
}

impl alacritty_terminal::grid::Dimensions for TermDims {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ScrollPosition {
    history_size: usize,
    display_offset: usize,
    rows: usize,
    cols: usize,
    alternate_screen: bool,
    history_limit: usize,
}

impl ScrollPosition {
    /// Returns the visible content's upward displacement, or `None` when history
    /// cannot distinguish scrolling from a reset, reflow, or scrollback eviction.
    pub(crate) fn scroll_since(self, previous: Self) -> Option<isize> {
        if self.rows != previous.rows
            || self.cols != previous.cols
            || self.alternate_screen
            || previous.alternate_screen
            || self.history_limit != previous.history_limit
            || self.history_size < previous.history_size
            || self.history_size >= self.history_limit
            || previous.history_size >= previous.history_limit
        {
            return None;
        }

        let current = isize::try_from(self.history_size.checked_sub(self.display_offset)?).ok()?;
        let previous =
            isize::try_from(previous.history_size.checked_sub(previous.display_offset)?).ok()?;
        current.checked_sub(previous)
    }
}

#[cfg(feature = "plugins")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Process {
    Running,
    Exited(Option<i32>),
}

#[derive(Debug)]
struct Meter {
    scrolled: AtomicU64,
    epoch: AtomicU64,
    #[cfg(feature = "plugins")]
    process: Mutex<Process>,
}

impl Meter {
    fn new() -> Self {
        Self {
            scrolled: AtomicU64::new(0),
            epoch: AtomicU64::new(0),
            #[cfg(feature = "plugins")]
            process: Mutex::new(Process::Running),
        }
    }

    fn scrolled(&self, lines: usize) {
        self.scrolled
            .fetch_add(u64::try_from(lines).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    fn invalidate(&self) {
        self.epoch.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(feature = "plugins")]
    fn exited(&self, code: Option<i32>) {
        *self.process.lock().unwrap_or_else(PoisonError::into_inner) = Process::Exited(code);
    }

    #[cfg(feature = "plugins")]
    fn process(&self) -> Process {
        *self.process.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone)]
pub(crate) struct TerminalLive {
    term: Arc<FairMutex<Term<TerminalListener>>>,
    meter: Arc<Meter>,
    history_limit: usize,
}

pub(crate) struct Terminal {
    live: TerminalLive,
    pump: pty_loop::LoopHandle,
    pub(crate) size: (u16, u16),
    pub(crate) name: String,
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal")
            .field("size", &self.size)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.pump.send(pty_loop::Msg::Shutdown);
    }
}

fn default_shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| {
        if cfg!(target_os = "windows") {
            if std::process::Command::new("pwsh.exe")
                .args(["-NoProfile", "-Command", "exit"])
                .status()
                .is_ok_and(|s| s.success())
            {
                "pwsh.exe".to_string()
            } else {
                "powershell.exe".to_string()
            }
        } else {
            "/bin/bash".to_string()
        }
    })
}

fn window_size(rows: u16, cols: u16) -> WindowSize {
    WindowSize {
        num_lines: rows,
        num_cols: cols,
        cell_width: 10,
        cell_height: 20,
    }
}

impl Terminal {
    /// Spawn a shell in a PTY of the given size.
    ///
    /// # Errors
    /// Returns `Err` if the PTY cannot be created or the shell cannot be spawned.
    pub(crate) fn new(
        rows: u16,
        cols: u16,
        spec: TerminalSpec,
    ) -> anyhow::Result<(Self, mpsc::Receiver<TerminalEvent>)> {
        let program = spec.program.unwrap_or_else(default_shell);
        let name = std::path::Path::new(&program)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("terminal")
            .to_string();
        let options = Options {
            shell: Some(Shell::new(program, spec.args)),
            working_directory: spec.cwd,
            drain_on_exit: true,
            env: spec.env.into_iter().collect(),
            #[cfg(windows)]
            escape_args: true,
        };
        let pty = tty::new(&options, window_size(rows, cols), 0)
            .map_err(|e| anyhow::anyhow!("Failed to spawn PTY: {e}"))?;

        let history_limit = spec.history.unwrap_or(DEFAULT_HISTORY_LIMIT);
        let (tx, rx) = mpsc::channel();
        let config = Config {
            scrolling_history: history_limit + pty_loop::HISTORY_HEADROOM,
            ..Config::default()
        };
        let dims = TermDims {
            rows: rows as usize,
            cols: cols as usize,
        };
        let term = Arc::new(FairMutex::new(Term::new(
            config,
            &dims,
            TerminalListener(tx.clone()),
        )));
        let meter = Arc::new(Meter::new());
        let pump = pty_loop::spawn(
            pty,
            Arc::clone(&term),
            tx,
            Arc::clone(&meter),
            history_limit,
        )
        .map_err(|e| anyhow::anyhow!("Failed to start terminal I/O: {e}"))?;

        Ok((
            Self {
                live: TerminalLive {
                    term,
                    meter,
                    history_limit,
                },
                pump,
                size: (rows, cols),
                name,
            },
            rx,
        ))
    }

    #[cfg(feature = "plugins")]
    #[must_use]
    pub(crate) fn live(&self) -> TerminalLive {
        self.live.clone()
    }

    /// Resize the PTY and the terminal grid.
    pub(crate) fn resize(&mut self, rows: u16, cols: u16) {
        let changed = self.size != (rows, cols);
        self.size = (rows, cols);
        let new_dims = TermDims {
            rows: rows as usize,
            cols: cols as usize,
        };
        {
            let mut term = self.live.term.lock();
            term.resize(new_dims);
            pty_loop::trim_history(&mut term, self.live.history_limit);
            if changed {
                self.live.meter.invalidate();
            }
        }
        self.pump
            .send(pty_loop::Msg::Resize(window_size(rows, cols)));
    }

    /// Write raw bytes to the PTY.
    pub(crate) fn write(&mut self, data: &[u8]) {
        if !data.is_empty() {
            self.pump.send(pty_loop::Msg::Input(data.to_vec()));
        }
    }

    pub(crate) fn scroll_display(&self, delta: i32) {
        use alacritty_terminal::grid::Scroll;
        self.live
            .term
            .lock()
            .grid_mut()
            .scroll_display(Scroll::Delta(delta));
    }

    pub(crate) fn scroll_to_bottom(&self) {
        use alacritty_terminal::grid::Scroll;
        self.live
            .term
            .lock()
            .grid_mut()
            .scroll_display(Scroll::Bottom);
    }

    #[must_use]
    pub(crate) fn read_screen(
        &self,
    ) -> (
        String,
        usize,
        usize,
        crate::color::CellColorSpans,
        ScrollPosition,
    ) {
        read_term_screen(&self.live.term, self.live.history_limit)
    }
}

fn read_term_screen(
    term_arc: &Arc<FairMutex<Term<TerminalListener>>>,
    history_limit: usize,
) -> (
    String,
    usize,
    usize,
    crate::color::CellColorSpans,
    ScrollPosition,
) {
    use alacritty_terminal::grid::Dimensions as _;

    let term = term_arc.lock();
    let grid = term.grid();

    let num_cols = grid.columns();
    let num_lines = grid.screen_lines();
    let display_offset = i32::try_from(grid.display_offset()).unwrap_or(i32::MAX);
    let scroll_position = ScrollPosition {
        history_size: grid.history_size(),
        display_offset: grid.display_offset(),
        rows: num_lines,
        cols: num_cols,
        alternate_screen: term
            .mode()
            .contains(alacritty_terminal::term::TermMode::ALT_SCREEN),
        history_limit,
    };

    let cursor_point = grid.cursor.point;
    let cursor_abs = cursor_point.line.0;
    let cursor_line_in_view = cursor_abs + display_offset;
    let cursor_line = usize::try_from(cursor_line_in_view)
        .ok()
        .filter(|&line| line < num_lines)
        .unwrap_or(num_lines);
    let cursor_col = cursor_point.column.0.min(num_cols.saturating_sub(1));

    let mut lines: Vec<String> = Vec::with_capacity(num_lines);
    let mut color_spans: crate::color::CellColorSpans = Vec::new();
    let mut byte_offset: usize = 0;
    let mut span_start: usize = 0;
    let mut span_fg: Option<crate::color::Color> = None;
    let mut span_background: Option<crate::color::Color> = None;

    for line_idx in 0..num_lines {
        let line = alacritty_terminal::index::Line(
            i32::try_from(line_idx).unwrap_or(i32::MAX) - display_offset,
        );
        let mut line_chars: Vec<char> = Vec::with_capacity(num_cols);
        let mut line_cell_colors: Vec<(Option<crate::color::Color>, Option<crate::color::Color>)> =
            Vec::with_capacity(num_cols);
        for col_idx in 0..num_cols {
            let col = alacritty_terminal::index::Column(col_idx);
            let cell = &grid[line][col];
            line_chars.push(cell.c);
            line_cell_colors.push((
                alacritty_color_to_rift(cell.fg),
                alacritty_color_to_rift(cell.bg),
            ));
        }

        let last_non_space = line_chars.iter().rposition(|&c| c != ' ');
        let trim_to = if line_idx == cursor_line {
            let cursor_end = (cursor_col + 1).min(num_cols);
            last_non_space.map_or(cursor_end, |idx| (idx + 1).max(cursor_end))
        } else {
            last_non_space.map_or(0, |idx| idx + 1)
        };

        lines.push(line_chars[..trim_to].iter().collect());

        for col_idx in 0..trim_to {
            let (fg, bg) = line_cell_colors[col_idx];
            let ch_bytes = line_chars[col_idx].len_utf8();
            if (fg, bg) != (span_fg, span_background) {
                if (span_fg.is_some() || span_background.is_some()) && byte_offset > span_start {
                    color_spans.push((span_start..byte_offset, (span_fg, span_background)));
                }
                span_start = byte_offset;
                span_fg = fg;
                span_background = bg;
            }
            byte_offset += ch_bytes;
        }

        if (span_fg.is_some() || span_background.is_some()) && byte_offset > span_start {
            color_spans.push((span_start..byte_offset, (span_fg, span_background)));
        }
        span_fg = None;
        span_background = None;

        if line_idx + 1 < num_lines {
            byte_offset += 1;
        }
        span_start = byte_offset;
    }
    drop(term);

    let content = lines.join("\n");
    (
        content,
        cursor_line,
        cursor_col,
        color_spans,
        scroll_position,
    )
}

const fn alacritty_color_to_rift(
    c: alacritty_terminal::vte::ansi::Color,
) -> Option<crate::color::Color> {
    use crate::color::Color;
    use alacritty_terminal::vte::ansi::{Color as AColor, NamedColor};

    match c {
        AColor::Named(
            NamedColor::Foreground
            | NamedColor::Background
            | NamedColor::BrightForeground
            | NamedColor::DimForeground
            | NamedColor::Cursor,
        ) => None,
        AColor::Named(NamedColor::Black | NamedColor::DimBlack) => Some(Color::Black),
        AColor::Named(NamedColor::Red | NamedColor::DimRed) => Some(Color::DarkRed),
        AColor::Named(NamedColor::Green | NamedColor::DimGreen) => Some(Color::DarkGreen),
        AColor::Named(NamedColor::Yellow | NamedColor::DimYellow) => Some(Color::DarkYellow),
        AColor::Named(NamedColor::Blue | NamedColor::DimBlue) => Some(Color::DarkBlue),
        AColor::Named(NamedColor::Magenta | NamedColor::DimMagenta) => Some(Color::DarkMagenta),
        AColor::Named(NamedColor::Cyan | NamedColor::DimCyan) => Some(Color::DarkCyan),
        AColor::Named(NamedColor::White | NamedColor::DimWhite) => Some(Color::Grey),
        AColor::Named(NamedColor::BrightBlack) => Some(Color::DarkGrey),
        AColor::Named(NamedColor::BrightRed) => Some(Color::Red),
        AColor::Named(NamedColor::BrightGreen) => Some(Color::Green),
        AColor::Named(NamedColor::BrightYellow) => Some(Color::Yellow),
        AColor::Named(NamedColor::BrightBlue) => Some(Color::Blue),
        AColor::Named(NamedColor::BrightMagenta) => Some(Color::Magenta),
        AColor::Named(NamedColor::BrightCyan) => Some(Color::Cyan),
        AColor::Named(NamedColor::BrightWhite) => Some(Color::White),
        AColor::Indexed(n) => Some(Color::Ansi256(n)),
        AColor::Spec(rgb) => Some(Color::Rgb {
            r: rgb.r,
            g: rgb.g,
            b: rgb.b,
        }),
    }
}

#[cfg(test)]
#[path = "terminal_tests.rs"]
mod terminal_tests;
