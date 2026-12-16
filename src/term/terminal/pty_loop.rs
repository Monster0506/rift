use super::{Meter, TerminalEvent, TerminalListener};
use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty as _, EventedReadWrite as _};
#[cfg(windows)]
use alacritty_terminal::tty::{PTY_CHILD_EVENT_TOKEN, PTY_READ_WRITE_TOKEN};
use alacritty_terminal::vte::ansi::Processor;
use polling::{Event, Events, PollMode, Poller};
use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::num::NonZeroUsize;
use std::process::ExitStatus;
use std::sync::{mpsc, Arc};
use std::time::Instant;

#[cfg(not(windows))]
const PTY_READ_WRITE_TOKEN: usize = 0;
#[cfg(not(windows))]
const PTY_CHILD_EVENT_TOKEN: usize = 1;
const READ_BUFFER_SIZE: usize = 0x10_0000;
const MAX_LOCKED_READ: usize = u16::MAX as usize;
const TRIM_BATCH: usize = 256;
#[cfg(target_os = "linux")]
const LINUX_EIO: i32 = 5;
pub(super) const HISTORY_HEADROOM: usize = 1 << 17;

pub(super) enum Msg {
    Input(Vec<u8>),
    Resize(WindowSize),
    Shutdown,
}

#[derive(Clone)]
pub(super) struct LoopHandle {
    tx: mpsc::Sender<Msg>,
    poller: Arc<Poller>,
}

impl LoopHandle {
    pub(super) fn send(&self, msg: Msg) {
        if self.tx.send(msg).is_ok() {
            let _ = self.poller.notify();
        }
    }
}

#[derive(Clone, Copy)]
struct Reading {
    history: usize,
    alt: bool,
}

impl Reading {
    fn of(term: &Term<TerminalListener>) -> Self {
        Self {
            history: term.grid().history_size(),
            alt: term.mode().contains(TermMode::ALT_SCREEN),
        }
    }
}

pub(super) fn trim_history(term: &mut Term<TerminalListener>, limit: usize) {
    if term.mode().contains(TermMode::ALT_SCREEN) {
        return;
    }
    let grid = term.grid_mut();
    grid.update_history(limit);
    grid.update_history(limit + HISTORY_HEADROOM);
}

pub(super) struct Feeder {
    parser: Processor,
    meter: Arc<Meter>,
    limit: usize,
}

impl Feeder {
    pub(super) fn new(meter: Arc<Meter>, limit: usize) -> Self {
        Self {
            parser: Processor::new(),
            meter,
            limit,
        }
    }

    pub(super) fn feed(&mut self, term: &mut Term<TerminalListener>, bytes: &[u8]) {
        for byte in bytes {
            let before = Reading::of(term);
            self.parser.advance(term, std::slice::from_ref(byte));
            self.settle(term, before);
        }
        self.finish_chunk(term);
    }

    fn expire_sync(&mut self, term: &mut Term<TerminalListener>) {
        let before = Reading::of(term);
        self.parser.stop_sync(term);
        self.settle(term, before);
        self.finish_chunk(term);
    }

    fn settle(&self, term: &mut Term<TerminalListener>, before: Reading) {
        let after = Reading::of(term);
        if before.alt != after.alt || after.history < before.history {
            self.meter.invalidate();
        } else if after.history > before.history {
            self.meter.scrolled(after.history - before.history);
            if after.history + 1 >= self.limit + HISTORY_HEADROOM {
                self.meter.invalidate();
            }
        }
        if !after.alt && after.history > self.limit + TRIM_BATCH {
            trim_history(term, self.limit);
        }
    }

    fn finish_chunk(&self, term: &mut Term<TerminalListener>) {
        if term.grid().history_size() > self.limit {
            trim_history(term, self.limit);
        }
    }
}

struct Pending {
    data: Vec<u8>,
    written: usize,
}

struct Inbox {
    rx: mpsc::Receiver<Msg>,
    peeked: Option<Msg>,
}

impl Inbox {
    fn is_empty(&mut self) -> bool {
        if self.peeked.is_none() {
            self.peeked = self.rx.try_recv().ok();
        }
        self.peeked.is_none()
    }

    fn take(&mut self) -> Option<Msg> {
        self.peeked.take().or_else(|| self.rx.try_recv().ok())
    }
}

struct PtyLoop {
    pty: tty::Pty,
    poller: Arc<Poller>,
    inbox: Inbox,
    term: Arc<FairMutex<Term<TerminalListener>>>,
    events: mpsc::Sender<TerminalEvent>,
    feeder: Feeder,
    writes: VecDeque<Pending>,
    exited: bool,
    #[cfg(windows)]
    job: Option<crate::win_job::ProcessJob>,
}

pub(super) fn spawn(
    mut pty: tty::Pty,
    term: Arc<FairMutex<Term<TerminalListener>>>,
    events: mpsc::Sender<TerminalEvent>,
    meter: Arc<Meter>,
    limit: usize,
) -> io::Result<LoopHandle> {
    #[cfg(windows)]
    let job =
        crate::win_job::ProcessJob::contain(pty.child_watcher().raw_handle()).inspect(|job| {
            job.kill_on_close();
        });
    let poller = Arc::new(Poller::new()?);
    unsafe { pty.register(&poller, Event::readable(0), PollMode::Level)? };
    let (tx, rx) = mpsc::channel();
    let mut pty_loop = PtyLoop {
        pty,
        poller: Arc::clone(&poller),
        inbox: Inbox { rx, peeked: None },
        term,
        events,
        feeder: Feeder::new(meter, limit),
        writes: VecDeque::new(),
        exited: false,
        #[cfg(windows)]
        job,
    };
    std::thread::Builder::new()
        .name("PTY reader".into())
        .spawn(move || pty_loop.run())?;
    Ok(LoopHandle { tx, poller })
}

impl PtyLoop {
    fn run(&mut self) {
        let mut buf = vec![0u8; READ_BUFFER_SIZE];
        let capacity = NonZeroUsize::new(1024).unwrap_or(NonZeroUsize::MIN);
        let mut events = Events::with_capacity(capacity);
        let mut interest = Event::readable(0);
        'event_loop: loop {
            let timeout = self
                .feeder
                .parser
                .sync_timeout()
                .sync_timeout()
                .map(|at| at.saturating_duration_since(Instant::now()));
            events.clear();
            if let Err(error) = self.poller.wait(&mut events, timeout) {
                if error.kind() == ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if events.is_empty() && self.inbox.is_empty() {
                self.expire_sync();
                continue;
            }
            if !self.drain_inbox() {
                break;
            }
            for event in events.iter() {
                if !self.dispatch(&event, &mut buf) {
                    break 'event_loop;
                }
            }
            let wants_write = !self.writes.is_empty();
            if wants_write != interest.writable {
                interest.writable = wants_write;
                if self
                    .pty
                    .reregister(&self.poller, interest, PollMode::Level)
                    .is_err()
                {
                    break;
                }
            }
        }
        let _ = self.pty.deregister(&self.poller);
        if !self.exited {
            self.finish(None);
        }
        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.terminate(1);
        }
    }

    fn expire_sync(&mut self) {
        self.feeder.expire_sync(&mut self.term.lock());
        let _ = self.events.send(TerminalEvent::Wakeup);
    }

    fn drain_inbox(&mut self) -> bool {
        while let Some(msg) = self.inbox.take() {
            match msg {
                Msg::Input(data) => self.writes.push_back(Pending { data, written: 0 }),
                Msg::Resize(size) => self.pty.on_resize(size),
                Msg::Shutdown => return false,
            }
        }
        true
    }

    fn dispatch(&mut self, event: &Event, buf: &mut [u8]) -> bool {
        match event.key {
            PTY_CHILD_EVENT_TOKEN => {
                if let Some(ChildEvent::Exited(status)) = self.pty.next_child_event() {
                    let _ = self.pty_read(buf);
                    self.finish(status);
                    return false;
                }
                true
            }
            PTY_READ_WRITE_TOKEN => {
                if event.is_interrupt() {
                    return true;
                }
                if event.readable && !self.read_ok(buf) {
                    return false;
                }
                !event.writable || self.pty_write().is_ok()
            }
            _ => true,
        }
    }

    fn read_ok(&mut self, buf: &mut [u8]) -> bool {
        match self.pty_read(buf) {
            Ok(()) => true,
            #[cfg(target_os = "linux")]
            Err(error) if error.raw_os_error() == Some(LINUX_EIO) => true,
            Err(_) => false,
        }
    }

    fn finish(&mut self, status: Option<ExitStatus>) {
        self.exited = true;
        let code = status.and_then(|status| status.code());
        #[cfg(feature = "plugins")]
        self.feeder.meter.exited(code);
        let _ = self.events.send(TerminalEvent::ChildExit(code));
        let _ = self.events.send(TerminalEvent::Wakeup);
    }

    fn pty_read(&mut self, buf: &mut [u8]) -> io::Result<()> {
        let term = Arc::clone(&self.term);
        let _lease = term.lease();
        let mut guard = None;
        let mut unprocessed = 0;
        let mut processed = 0;
        loop {
            match self.pty.reader().read(&mut buf[unprocessed..]) {
                Ok(0) if unprocessed == 0 => break,
                Ok(got) => unprocessed += got,
                Err(error) => match error.kind() {
                    ErrorKind::Interrupted | ErrorKind::WouldBlock => {
                        if unprocessed == 0 {
                            break;
                        }
                    }
                    _ => return Err(error),
                },
            }
            let locked = match &mut guard {
                Some(locked) => locked,
                None => guard.insert(match term.try_lock_unfair() {
                    None if unprocessed >= READ_BUFFER_SIZE => term.lock_unfair(),
                    None => continue,
                    Some(locked) => locked,
                }),
            };
            self.feeder.feed(locked, &buf[..unprocessed]);
            processed += unprocessed;
            unprocessed = 0;
            if processed >= MAX_LOCKED_READ {
                break;
            }
        }
        if processed > 0 && self.feeder.parser.sync_bytes_count() < processed {
            let _ = self.events.send(TerminalEvent::Wakeup);
        }
        Ok(())
    }

    fn pty_write(&mut self) -> io::Result<()> {
        while let Some(front) = self.writes.front_mut() {
            match self.pty.writer().write(&front.data[front.written..]) {
                Ok(0) => break,
                Ok(count) => {
                    front.written += count;
                    if front.written >= front.data.len() {
                        self.writes.pop_front();
                    }
                }
                Err(error) => match error.kind() {
                    ErrorKind::Interrupted | ErrorKind::WouldBlock => break,
                    _ => return Err(error),
                },
            }
        }
        Ok(())
    }
}
