//! Crossterm-based terminal backend
//! Cross-platform terminal operations using crossterm

use crossbeam_channel::{bounded, Receiver, Select};
use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEvent, KeyModifiers},
    execute, queue,
    style::{Color as CrosstermColor, ResetColor, SetBackgroundColor, SetForegroundColor},
    terminal::{self, ClearType},
};
use std::io::{stdout, BufWriter, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::color::Color;
use crate::error::RiftError;
use crate::key::{InputEvent, Key, KeyCode as RiftCode, Mods};
use crate::screen_buffer::{AttrKind, StyleOp};
use crate::term::{CursorShape, Size, TerminalBackend};

/// Convert the core `Color` type to crossterm's `Color`.
#[must_use]
const fn color_to_crossterm(color: Color) -> CrosstermColor {
    match color {
        Color::Reset => CrosstermColor::Reset,
        Color::Black => CrosstermColor::Black,
        Color::DarkGrey => CrosstermColor::DarkGrey,
        Color::Red => CrosstermColor::Red,
        Color::DarkRed => CrosstermColor::DarkRed,
        Color::Green => CrosstermColor::Green,
        Color::DarkGreen => CrosstermColor::DarkGreen,
        Color::Yellow => CrosstermColor::Yellow,
        Color::DarkYellow => CrosstermColor::DarkYellow,
        Color::Blue => CrosstermColor::Blue,
        Color::DarkBlue => CrosstermColor::DarkBlue,
        Color::Magenta => CrosstermColor::Magenta,
        Color::DarkMagenta => CrosstermColor::DarkMagenta,
        Color::Cyan => CrosstermColor::Cyan,
        Color::DarkCyan => CrosstermColor::DarkCyan,
        Color::White => CrosstermColor::White,
        Color::Grey => CrosstermColor::Grey,
        Color::Ansi256(n) => CrosstermColor::AnsiValue(n),
        Color::Rgb { r, g, b } => CrosstermColor::Rgb { r, g, b },
    }
}

#[cfg(test)]
/// Convert crossterm's `Color` to the core `Color` type.
#[must_use]
const fn color_from_crossterm(color: CrosstermColor) -> Color {
    match color {
        CrosstermColor::Reset => Color::Reset,
        CrosstermColor::Black => Color::Black,
        CrosstermColor::DarkGrey => Color::DarkGrey,
        CrosstermColor::Red => Color::Red,
        CrosstermColor::DarkRed => Color::DarkRed,
        CrosstermColor::Green => Color::Green,
        CrosstermColor::DarkGreen => Color::DarkGreen,
        CrosstermColor::Yellow => Color::Yellow,
        CrosstermColor::DarkYellow => Color::DarkYellow,
        CrosstermColor::Blue => Color::Blue,
        CrosstermColor::DarkBlue => Color::DarkBlue,
        CrosstermColor::Magenta => Color::Magenta,
        CrosstermColor::DarkMagenta => Color::DarkMagenta,
        CrosstermColor::Cyan => Color::Cyan,
        CrosstermColor::DarkCyan => Color::DarkCyan,
        CrosstermColor::White => Color::White,
        CrosstermColor::Grey => Color::Grey,
        CrosstermColor::AnsiValue(n) => Color::Ansi256(n),
        CrosstermColor::Rgb { r, g, b } => Color::Rgb { r, g, b },
    }
}

/// The crossterm `Attribute` for turning one text attribute on or off.
const fn crossterm_attr(kind: AttrKind, on: bool) -> crossterm::style::Attribute {
    use crossterm::style::Attribute;
    match (kind, on) {
        (AttrKind::Bold, true) => Attribute::Bold,
        (AttrKind::Bold, false) => Attribute::NormalIntensity,
        (AttrKind::Italic, true) => Attribute::Italic,
        (AttrKind::Italic, false) => Attribute::NoItalic,
        (AttrKind::Underline, true) => Attribute::Underlined,
        (AttrKind::Underline, false) => Attribute::NoUnderline,
        (AttrKind::Strike, true) => Attribute::CrossedOut,
        (AttrKind::Strike, false) => Attribute::NotCrossedOut,
        (AttrKind::Reverse, true) => Attribute::Reverse,
        (AttrKind::Reverse, false) => Attribute::NoReverse,
    }
}

/// Serialize a terminal-agnostic `StyleOp` sequence into ANSI escape bytes.
/// The one place `screen_buffer`'s diff output meets crossterm's encoder.
///
/// # Errors
/// Returns `Err` if a style op cannot be encoded into `buf`.
pub(crate) fn encode_style_ops(ops: &[StyleOp], buf: &mut Vec<u8>) -> Result<(), RiftError> {
    use crossterm::style::{Attribute, SetAttribute};

    for op in ops {
        match *op {
            StyleOp::ResetColor => {
                queue!(buf, ResetColor).map_err(|e| format!("Failed to reset colors: {e}"))?;
            }
            StyleOp::SetForeground(color) => {
                queue!(buf, SetForegroundColor(color_to_crossterm(color)))
                    .map_err(|e| format!("Failed to set fg: {e}"))?;
            }
            StyleOp::SetBackground(color) => {
                queue!(buf, SetBackgroundColor(color_to_crossterm(color)))
                    .map_err(|e| format!("Failed to set bg: {e}"))?;
            }
            StyleOp::SetAttr(kind, on) => {
                queue!(buf, SetAttribute(crossterm_attr(kind, on)))
                    .map_err(|e| format!("Failed to set attr: {e}"))?;
            }
            StyleOp::ResetAttrs => {
                queue!(buf, SetAttribute(Attribute::Reset))
                    .map_err(|e| format!("Failed to reset attrs: {e}"))?;
            }
        }
    }
    Ok(())
}

const INPUT_CAPACITY: usize = 128;
// Synchronous crossterm has no public wake handle. Only the reader wakes
// on this timeout, to check for shutdown; input ends the wait immediately.
const STOP_CHECK_INTERVAL: Duration = Duration::from_millis(200);

struct InputReader {
    events: Receiver<Result<InputEvent, RiftError>>,
    stopping: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

impl InputReader {
    fn spawn(
        mut next: impl FnMut(Duration) -> Result<Option<Event>, RiftError> + Send + 'static,
    ) -> Result<Self, RiftError> {
        let (tx, events) = bounded(INPUT_CAPACITY);
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopping);
        let worker = thread::Builder::new()
            .name("rift-input".into())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match next(STOP_CHECK_INTERVAL) {
                        Ok(Some(event)) => {
                            if let Some(input) = translate_event(event) {
                                if tx.send(Ok(input)).is_err() {
                                    break;
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(err) => {
                            let _ = tx.send(Err(err));
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed to start terminal input reader: {e}"))?;
        Ok(Self {
            events,
            stopping,
            worker,
        })
    }

    fn stop(self) {
        self.stopping.store(true, Ordering::Relaxed);
        // Release a blocked send before joining, even if the queue is full.
        drop(self.events);
        let _ = self.worker.join();
    }

    fn poll(&self, duration: Duration) -> bool {
        // Leave the payload in the queue: a render-time probe must not
        // hide the next event (or error) from the editor's select.
        if !duration.is_zero() && self.events.is_empty() {
            let mut wait = Select::new();
            wait.recv(&self.events);
            let _ = wait.ready_timeout(duration);
        }
        !self.events.is_empty() || self.worker.is_finished()
    }
}

fn poll_console(duration: Duration) -> Result<bool, RiftError> {
    event::poll(duration).map_err(|e| format!("Failed to poll event: {e}").into())
}

fn read_console() -> Result<Event, RiftError> {
    event::read().map_err(|e| format!("Failed to read event: {e}").into())
}

fn translate_event(event: Event) -> Option<InputEvent> {
    match event {
        Event::Key(key) if key.kind == event::KeyEventKind::Press => {
            translate_key_event(key).map(InputEvent::Key)
        }
        Event::Paste(text) => Some(InputEvent::Paste(text)),
        Event::Resize(cols, rows) => Some(InputEvent::Resize(cols, rows)),
        Event::FocusGained => Some(InputEvent::Focus(true)),
        Event::FocusLost => Some(InputEvent::Focus(false)),
        _ => None,
    }
}

/// Crossterm-based terminal backend implementation, generic over its output
/// sink so the same ANSI encoding path can target a buffer instead of a TTY.
pub struct CrosstermBackend<W: Write = std::io::Stdout> {
    writer: BufWriter<W>,
    input: Option<InputReader>,
    raw_mode_enabled: bool,
    alternate_screen_enabled: bool,
}

impl CrosstermBackend<std::io::Stdout> {
    /// Create a backend that writes to stdout.
    ///
    /// # Errors
    /// Never returns `Err` today; the `Result` keeps the constructor fallible.
    pub fn new() -> Result<Self, String> {
        Ok(Self::with_writer(stdout()))
    }
}

impl<W: Write> CrosstermBackend<W> {
    /// Build a backend that encodes through the same crossterm calls as
    /// `new()` but writes to `writer` instead of stdout (no TTY required).
    pub(crate) fn with_writer(writer: W) -> Self {
        Self {
            // Sized so a full colored frame flushes in one write syscall.
            writer: BufWriter::with_capacity(256 * 1024, writer),
            input: None,
            raw_mode_enabled: false,
            alternate_screen_enabled: false,
        }
    }
}

// Ensures raw mode and the alternate screen are restored even if a fallible
// call (e.g. `?`) or a panic drops the backend before `deinit()` runs.
impl<W: Write> Drop for CrosstermBackend<W> {
    fn drop(&mut self) {
        self.deinit();
    }
}

impl<W: Write> TerminalBackend for CrosstermBackend<W> {
    fn init(&mut self) -> Result<(), RiftError> {
        // Enable alternate screen buffer (prevents scrolling in main buffer)
        execute!(self.writer, terminal::EnterAlternateScreen)
            .map_err(|e| format!("Failed to enter alternate screen: {e}"))?;
        self.alternate_screen_enabled = true;

        // Enable raw mode
        terminal::enable_raw_mode().map_err(|e| format!("Failed to enable raw mode: {e}"))?;
        self.raw_mode_enabled = true;

        // Bracketed paste (Unix only): crossterm's Windows backend can't
        // parse ESC[200~/[201~ - it delivers a real Escape keypress first, which exits Insert mode mid-paste.
        #[cfg(not(windows))]
        let _ = execute!(self.writer, event::EnableBracketedPaste);
        let _ = execute!(self.writer, event::EnableFocusChange);

        // Hide cursor during rendering
        execute!(self.writer, cursor::Hide).map_err(|e| format!("Failed to hide cursor: {e}"))?;

        self.writer
            .flush()
            .map_err(|e| format!("Failed to flush: {e}"))?;
        Ok(())
    }

    fn deinit(&mut self) {
        if let Some(input) = self.input.take() {
            input.stop();
        }

        // Frames retain SGR state; do not leak it back to the shell.
        let _ = execute!(self.writer, ResetColor, cursor::Show);

        #[cfg(not(windows))]
        let _ = execute!(self.writer, event::DisableBracketedPaste);
        let _ = execute!(self.writer, event::DisableFocusChange);

        if self.raw_mode_enabled {
            let _ = terminal::disable_raw_mode();
            self.raw_mode_enabled = false;
        }

        // Exit alternate screen buffer
        if self.alternate_screen_enabled {
            let _ = execute!(self.writer, terminal::LeaveAlternateScreen);
            self.alternate_screen_enabled = false;
        }
        let _ = self.writer.flush();
    }

    fn start_input(&mut self) -> Result<(), RiftError> {
        if self.input.is_none() {
            // Only this thread may call crossterm poll/read until deinit.
            self.input = Some(InputReader::spawn(|timeout| {
                poll_console(timeout)?.then(read_console).transpose()
            })?);
        }
        Ok(())
    }

    fn register_input<'a>(&'a self, wait: &mut Select<'a>) -> bool {
        let Some(input) = &self.input else {
            return false;
        };
        wait.recv(&input.events);
        true
    }

    fn poll(&mut self, duration: Duration) -> Result<bool, RiftError> {
        match &self.input {
            Some(input) => Ok(input.poll(duration)),
            None => poll_console(duration),
        }
    }

    fn read_event(&mut self) -> Result<Option<InputEvent>, RiftError> {
        match &self.input {
            Some(input) => input
                .events
                .recv()
                .map_err(|_| "Terminal input reader disconnected")?
                .map(Some),
            None => Ok(translate_event(read_console()?)),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), RiftError> {
        self.writer
            .write_all(bytes)
            .map_err(|e| format!("Write failed: {e}"))?;
        Ok(())
    }

    fn flush(&mut self) -> Result<(), RiftError> {
        self.writer
            .flush()
            .map_err(|e| format!("Flush failed: {e}").into())
    }

    fn get_size(&self) -> Result<Size, RiftError> {
        let (cols, rows) =
            terminal::size().map_err(|e| format!("Failed to get terminal size: {e}"))?;
        Ok(Size { rows, cols })
    }

    fn cell_pixel_size(&self) -> Option<(u16, u16)> {
        // Unsupported on Windows; many Unix terminals report zero pixels.
        let size = terminal::window_size().ok()?;
        if size.columns == 0 || size.rows == 0 {
            return None;
        }
        let cell = (size.width / size.columns, size.height / size.rows);
        (cell.0 > 0 && cell.1 > 0).then_some(cell)
    }

    fn clear_screen(&mut self) -> Result<(), RiftError> {
        execute!(self.writer, terminal::Clear(ClearType::All))
            .map_err(|e| format!("Failed to clear screen: {e}"))?;
        execute!(self.writer, cursor::MoveTo(0, 0))
            .map_err(|e| format!("Failed to move cursor: {e}"))?;
        Ok(())
    }

    fn move_cursor(&mut self, row: u16, col: u16) -> Result<(), RiftError> {
        queue!(self.writer, cursor::MoveTo(col, row))
            .map_err(|e| format!("Failed to move cursor: {e}"))?;
        Ok(())
    }

    fn hide_cursor(&mut self) -> Result<(), RiftError> {
        queue!(self.writer, cursor::Hide).map_err(|e| format!("Failed to hide cursor: {e}"))?;
        Ok(())
    }

    fn show_cursor(&mut self) -> Result<(), RiftError> {
        queue!(self.writer, cursor::Show).map_err(|e| format!("Failed to show cursor: {e}"))?;
        Ok(())
    }

    fn clear_to_end_of_line(&mut self) -> Result<(), RiftError> {
        execute!(self.writer, terminal::Clear(ClearType::UntilNewLine))
            .map_err(|e| format!("Failed to clear to end of line: {e}"))?;
        Ok(())
    }

    fn set_cursor_shape(&mut self, shape: CursorShape) -> Result<(), RiftError> {
        let style = match shape {
            CursorShape::SteadyBlock => cursor::SetCursorStyle::SteadyBlock,
            CursorShape::SteadyBar => cursor::SetCursorStyle::SteadyBar,
        };
        queue!(self.writer, style).map_err(|e| format!("Failed to set cursor shape: {e}"))?;
        Ok(())
    }
}

/// Translate crossterm `KeyEvent` to our `Key`. Unmapped codes yield `None`.
fn translate_key_event(key_event: KeyEvent) -> Option<Key> {
    let mods = translate_mods(key_event.modifiers);

    let code = match key_event.code {
        KeyCode::Char(ch) => return translate_char(ch, mods),
        KeyCode::Backspace => RiftCode::Backspace,
        KeyCode::Enter => RiftCode::Enter,
        KeyCode::Esc => RiftCode::Esc,
        KeyCode::Tab => RiftCode::Tab,
        KeyCode::BackTab => return Some(Key::new(RiftCode::Tab, mods | Mods::SHIFT)),
        KeyCode::Up => RiftCode::Up,
        KeyCode::Down => RiftCode::Down,
        KeyCode::Left => RiftCode::Left,
        KeyCode::Right => RiftCode::Right,
        KeyCode::Home => RiftCode::Home,
        KeyCode::End => RiftCode::End,
        KeyCode::PageUp => RiftCode::PageUp,
        KeyCode::PageDown => RiftCode::PageDown,
        KeyCode::Delete => RiftCode::Delete,
        KeyCode::Insert => RiftCode::Insert,
        KeyCode::F(n) => RiftCode::F(n),
        _ => return None,
    };
    Some(Key::new(code, mods))
}

fn translate_mods(modifiers: KeyModifiers) -> Mods {
    let mut mods = Mods::NONE;
    if modifiers.contains(KeyModifiers::SHIFT) {
        mods = mods | Mods::SHIFT;
    }
    if modifiers.contains(KeyModifiers::CONTROL) {
        mods = mods | Mods::CTRL;
    }
    if modifiers.contains(KeyModifiers::ALT) {
        mods = mods | Mods::ALT;
    }
    mods
}

fn translate_char(ch: char, mods: Mods) -> Option<Key> {
    // Some terminals send Enter as a character.
    if ch == '\r' || ch == '\n' {
        return Some(Key::new(RiftCode::Enter, mods));
    }

    if ch == '\t' {
        return Some(Key::new(RiftCode::Tab, mods));
    }

    // A raw control byte (e.g. ^W) is Ctrl+letter.
    if ch.is_control() {
        let letter = match ch {
            '\u{1}'..='\u{1a}' => (ch as u8 + b'a' - 1) as char,
            _ => return None,
        };
        return Some(Key::new(RiftCode::Char(letter), mods | Mods::CTRL));
    }

    // Windows reports AltGr as Ctrl+Alt: the character is the text. Non-ASCII
    // under a single modifier is text too.
    let altgr = mods.contains(Mods::CTRL) && mods.contains(Mods::ALT);
    if altgr || !ch.is_ascii() {
        return Some(Key::char(ch));
    }
    Some(Key::new(RiftCode::Char(ch), mods))
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
