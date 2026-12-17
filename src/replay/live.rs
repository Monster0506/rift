use crate::editor::Editor;
use crate::error::{ErrorType, RiftError};
use crate::key::notation::parse_key_sequence;
use crate::key::{InputEvent, Key};
use crate::term::crossterm::CrosstermBackend;
use crate::term::{CursorShape, Size, TerminalBackend};
use crossbeam_channel::{unbounded, Receiver, Select};
use std::cell::Cell;
use std::io::Write;
use std::rc::Rc;
use std::time::{Duration, Instant};

const INPUT_CLOSED: &str = "LIVE_INPUT_CLOSED";
const SETUP_SETTLE: Duration = Duration::from_millis(500);

pub struct LiveScript<'a> {
    pub file: Option<&'a str>,
    pub rows: u16,
    pub cols: u16,
    pub warmup: Duration,
    pub setup: &'a str,
    pub keys: &'a str,
    pub repeat: usize,
    pub interval: Duration,
    pub tail: Duration,
}

#[derive(Debug, Clone, Copy)]
pub struct Flush {
    pub at: Instant,
    pub bytes: usize,
    pub keys_read: usize,
}

#[derive(Debug, Default)]
pub struct LiveReport {
    pub measured_from: usize,
    pub sent: Vec<Instant>,
    pub read: Vec<Instant>,
    pub flushes: Vec<Flush>,
}

struct CountingSink(Rc<Cell<usize>>);

impl Write for CountingSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.set(self.0.get() + buf.len());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct LiveBackend {
    output: CrosstermBackend<CountingSink>,
    written: Rc<Cell<usize>>,
    flushed: usize,
    size: Size,
    input: Receiver<Key>,
    read: Vec<Instant>,
    flushes: Vec<Flush>,
}

impl TerminalBackend for LiveBackend {
    fn init(&mut self) -> Result<(), RiftError> {
        Ok(())
    }

    fn deinit(&mut self) {}

    fn register_input<'a>(&'a self, wait: &mut Select<'a>) -> bool {
        wait.recv(&self.input);
        true
    }

    fn poll(&mut self, duration: Duration) -> Result<bool, RiftError> {
        if !self.input.is_empty() {
            return Ok(true);
        }
        let mut wait = Select::new();
        wait.recv(&self.input);
        Ok(if duration.is_zero() {
            wait.try_ready().is_ok()
        } else {
            wait.ready_timeout(duration).is_ok()
        })
    }

    fn read_event(&mut self) -> Result<Option<InputEvent>, RiftError> {
        let key = self
            .input
            .recv()
            .map_err(|_| RiftError::new(ErrorType::Execution, INPUT_CLOSED, "live input closed"))?;
        self.read.push(Instant::now());
        Ok(Some(InputEvent::Key(key)))
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), RiftError> {
        self.output.write(bytes)
    }

    fn flush(&mut self) -> Result<(), RiftError> {
        self.output.flush()?;
        let written = self.written.get();
        self.flushes.push(Flush {
            at: Instant::now(),
            bytes: written - self.flushed,
            keys_read: self.read.len(),
        });
        self.flushed = written;
        Ok(())
    }

    fn get_size(&self) -> Result<Size, RiftError> {
        Ok(self.size)
    }

    fn clear_screen(&mut self) -> Result<(), RiftError> {
        self.output.clear_screen()
    }

    fn move_cursor(&mut self, row: u16, col: u16) -> Result<(), RiftError> {
        self.output.move_cursor(row, col)
    }

    fn hide_cursor(&mut self) -> Result<(), RiftError> {
        self.output.hide_cursor()
    }

    fn show_cursor(&mut self) -> Result<(), RiftError> {
        self.output.show_cursor()
    }

    fn clear_to_end_of_line(&mut self) -> Result<(), RiftError> {
        self.output.clear_to_end_of_line()
    }

    fn set_cursor_shape(&mut self, shape: CursorShape) -> Result<(), RiftError> {
        self.output.set_cursor_shape(shape)
    }
}

fn keys(notation: &str) -> Result<Vec<Key>, RiftError> {
    if notation.is_empty() {
        return Ok(Vec::new());
    }
    parse_key_sequence(notation).ok_or_else(|| {
        RiftError::new(
            ErrorType::Execution,
            "LIVE_KEYS",
            format!("bad key notation: {notation}"),
        )
    })
}

fn sleep_until(due: Instant) {
    let now = Instant::now();
    if due > now {
        std::thread::sleep(due - now);
    }
}

#[allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]
pub fn run(script: &LiveScript) -> Result<LiveReport, RiftError> {
    let setup = keys(script.setup)?;
    let pattern = keys(script.keys)?;
    let measured_from = setup.len();
    let (tx, input) = unbounded();
    let written = Rc::new(Cell::new(0));
    let backend = LiveBackend {
        output: CrosstermBackend::with_writer(CountingSink(Rc::clone(&written))),
        written,
        flushed: 0,
        size: Size {
            rows: script.rows,
            cols: script.cols,
        },
        input,
        read: Vec::new(),
        flushes: Vec::new(),
    };
    let mut editor = Editor::with_file(backend, script.file)?;

    let (warmup, interval, tail, repeat) =
        (script.warmup, script.interval, script.tail, script.repeat);
    let feeder = std::thread::spawn(move || {
        let mut sent = Vec::with_capacity(setup.len() + pattern.len() * repeat);
        std::thread::sleep(warmup);
        for key in setup {
            sent.push(Instant::now());
            let _ = tx.send(key);
        }
        let start = Instant::now() + SETUP_SETTLE;
        for (i, key) in pattern
            .iter()
            .cycle()
            .take(pattern.len() * repeat)
            .enumerate()
        {
            sleep_until(start + interval * u32::try_from(i).unwrap_or(u32::MAX));
            sent.push(Instant::now());
            if tx.send(*key).is_err() {
                break;
            }
        }
        std::thread::sleep(tail);
        sent
    });

    let result = editor.run();
    let sent = feeder.join().expect("feeder thread panicked");
    if let Err(e) = result {
        if e.code != INPUT_CLOSED {
            return Err(e);
        }
    }
    Ok(LiveReport {
        measured_from,
        sent,
        read: std::mem::take(&mut editor.term.read),
        flushes: std::mem::take(&mut editor.term.flushes),
    })
}
