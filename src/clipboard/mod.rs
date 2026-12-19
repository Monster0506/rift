use std::collections::VecDeque;

use crate::buffer::api::BufferView;
use crate::buffer::TextBuffer;
use crate::character::Character;
use crate::floating_window::{FloatingWindow, WindowPosition, WindowStyle};
use crate::layer::{Cell, Layer};
use crate::selection::{Region, Target};
use crate::wrap::{MotionRange, RangeKind};

pub(crate) const DEFAULT_RING_CAPACITY: usize = 10;
const TOOLTIP_MAX_WIDTH: usize = 42;

#[cfg(feature = "plugins")]
pub(crate) type ClipSpan = ((usize, usize), (usize, usize));

#[derive(Debug, Clone)]
pub(crate) struct Clip {
    text: Vec<Character>,
    kind: RangeKind,
    #[cfg(feature = "plugins")]
    span: Option<ClipSpan>,
}

impl PartialEq for Clip {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text && self.kind == other.kind
    }
}

impl Eq for Clip {}

impl Clip {
    #[must_use]
    pub(crate) const fn new(text: Vec<Character>, kind: RangeKind) -> Self {
        Self {
            text,
            kind,
            #[cfg(feature = "plugins")]
            span: None,
        }
    }

    #[must_use]
    pub(crate) fn from_plain(text: Vec<Character>) -> Self {
        let kind = if text.last() == Some(&Character::Newline) {
            RangeKind::Linewise
        } else {
            RangeKind::Charwise
        };
        Self::new(text, kind)
    }

    #[must_use]
    pub(crate) fn text(&self) -> &[Character] {
        &self.text
    }

    #[must_use]
    pub(crate) const fn kind(&self) -> RangeKind {
        self.kind
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    pub(crate) const fn span(&self) -> Option<ClipSpan> {
        self.span
    }

    #[must_use]
    pub(crate) fn to_text(&self) -> String {
        let mut bytes = Vec::with_capacity(self.text.len());
        for ch in &self.text {
            ch.encode_utf8(&mut bytes);
        }
        String::from_utf8(bytes)
            .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
    }
}

pub(crate) struct ClipboardRing {
    entries: VecDeque<Clip>,
    capacity: usize,
    #[cfg(feature = "plugins")]
    revision: u64,
}

impl Default for ClipboardRing {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardRing {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            entries: VecDeque::with_capacity(DEFAULT_RING_CAPACITY),
            capacity: DEFAULT_RING_CAPACITY,
            #[cfg(feature = "plugins")]
            revision: 0,
        }
    }

    #[cfg(feature = "plugins")]
    #[must_use]
    pub(crate) const fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn edit_entry(&mut self, index: usize, clip: Option<Clip>) {
        if let Some(clip) = clip {
            self.entries[index] = clip;
        } else {
            self.entries.remove(index);
        }
        #[cfg(feature = "plugins")]
        {
            self.revision += 1;
        }
    }

    pub(crate) fn replace_entries(&mut self, ring: Self) {
        self.entries = ring.entries;
        #[cfg(feature = "plugins")]
        {
            self.revision += 1;
        }
    }

    pub(crate) fn push(&mut self, clip: Clip) {
        if clip.text.is_empty() {
            return;
        }
        #[cfg(feature = "plugins")]
        {
            self.revision += 1;
        }
        self.entries.push_front(clip);
        while self.entries.len() > self.capacity {
            self.entries.pop_back();
        }
    }

    #[cfg(test)]
    pub(crate) fn push_str(&mut self, text: &str, kind: RangeKind) {
        self.push(Clip::new(text.chars().map(Character::from).collect(), kind));
    }

    pub(crate) fn set_capacity(&mut self, new_capacity: usize) {
        let cap = new_capacity.max(1);
        #[cfg(feature = "plugins")]
        {
            self.revision += 1;
        }
        self.capacity = cap;
        while self.entries.len() > cap {
            self.entries.pop_back();
        }
    }

    #[must_use]
    pub(crate) const fn capacity(&self) -> usize {
        self.capacity
    }

    pub(crate) fn get(&self, index: usize) -> Option<&Clip> {
        self.entries.get(index)
    }

    #[must_use]
    pub(crate) fn most_recent(&self) -> Option<&Clip> {
        self.get(0)
    }

    #[must_use]
    pub(crate) const fn entries(&self) -> &VecDeque<Clip> {
        &self.entries
    }

    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub(crate) fn capture_text(buf: &TextBuffer, range: &MotionRange) -> Clip {
    Region::from_motion(range).map_or_else(
        || Clip::new(Vec::new(), range.kind),
        |region| capture_target(buf, &region.resolve(buf)),
    )
}

pub(crate) fn capture_target(buf: &TextBuffer, target: &Target) -> Clip {
    let text = buf
        .chars(target.start..target.end)
        .chain(target.last_line.then_some(Character::Newline))
        .collect();
    Clip {
        text,
        kind: target.kind,
        #[cfg(feature = "plugins")]
        span: Some((
            buf.char_to_row_byte_col(target.start),
            buf.char_to_row_byte_col(target.end),
        )),
    }
}

#[must_use]
pub(crate) fn normalize_newlines(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('\r') {
        return std::borrow::Cow::Borrowed(text);
    }

    std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
}

const SYSTEM_CLIPBOARD_REFRESH_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(250);

#[cfg(feature = "system_clipboard")]
const CLIPBOARD_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(200);

type ClipboardRead = Result<Option<String>, &'static str>;

#[cfg(feature = "system_clipboard")]
enum Request {
    Read(std::sync::mpsc::Sender<ClipboardRead>),
    Write(String, std::sync::mpsc::Sender<bool>),
}

#[cfg(feature = "system_clipboard")]
struct ClipboardWorker {
    requests: std::sync::mpsc::Sender<Request>,
}

#[cfg(feature = "system_clipboard")]
impl ClipboardWorker {
    fn new() -> Self {
        let (requests, rx) = std::sync::mpsc::channel::<Request>();
        std::thread::spawn(move || {
            let mut clipboard = arboard::Clipboard::new().ok();
            for request in rx {
                match request {
                    Request::Read(reply) => {
                        let text = match clipboard.as_mut().map(arboard::Clipboard::get_text) {
                            Some(Ok(text)) => Ok(Some(text)),
                            Some(Err(arboard::Error::ContentNotAvailable)) => Ok(None),
                            Some(Err(_)) => Err("Could not read the system clipboard"),
                            None => Err("System clipboard is unavailable"),
                        };
                        let _ = reply.send(text);
                    }
                    Request::Write(text, reply) => {
                        let written = clipboard
                            .as_mut()
                            .is_some_and(|cb| cb.set_text(text).is_ok());
                        let _ = reply.send(written);
                    }
                }
            }
        });
        Self { requests }
    }

    fn read(&self) -> ClipboardRead {
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.requests
            .send(Request::Read(reply_tx))
            .map_err(|_| "System clipboard is unavailable")?;
        reply_rx
            .recv_timeout(CLIPBOARD_READ_TIMEOUT)
            .map_err(|_| "System clipboard did not respond")?
    }

    fn write(&self, text: String) -> bool {
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        if self.requests.send(Request::Write(text, reply_tx)).is_err() {
            return false;
        }
        reply_rx
            .recv_timeout(CLIPBOARD_READ_TIMEOUT)
            .unwrap_or(false)
    }
}

#[cfg(feature = "system_clipboard")]
static WORKER: std::sync::LazyLock<ClipboardWorker> =
    std::sync::LazyLock::new(ClipboardWorker::new);

#[cfg(all(test, feature = "system_clipboard"))]
thread_local! {
    static TEST_CLIPBOARD: std::cell::RefCell<Option<ClipboardRead>> = const { std::cell::RefCell::new(None) };
    static FAIL_NEXT_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, feature = "system_clipboard"))]
pub(crate) fn set_test_clipboard(text: ClipboardRead) {
    TEST_CLIPBOARD.set(Some(text));
}

#[cfg(all(test, feature = "system_clipboard"))]
pub(crate) fn fail_next_clipboard_write() {
    FAIL_NEXT_WRITE.set(true);
}

#[cfg(feature = "system_clipboard")]
pub(crate) fn read_system_clipboard_text() -> ClipboardRead {
    #[cfg(test)]
    if let Some(text) = TEST_CLIPBOARD.with_borrow(Clone::clone) {
        return text;
    }
    WORKER.read()
}

#[cfg(feature = "system_clipboard")]
pub(crate) fn write_system_clipboard_text(text: String) -> bool {
    #[cfg(test)]
    if TEST_CLIPBOARD.with_borrow(Option::is_some) {
        if FAIL_NEXT_WRITE.replace(false) {
            return false;
        }
        return TEST_CLIPBOARD.with_borrow_mut(|slot| {
            let Some(Ok(value)) = slot else { return false };
            *value = Some(text);
            true
        });
    }
    WORKER.write(text)
}

#[cfg(not(feature = "system_clipboard"))]
pub(crate) fn write_system_clipboard_text(_text: String) -> bool {
    false
}

#[cfg(not(feature = "system_clipboard"))]
pub(crate) const fn read_system_clipboard_text() -> ClipboardRead {
    Err("System clipboard is unavailable in this build")
}

pub(crate) fn read_system_clip() -> Result<Option<Clip>, &'static str> {
    Ok(read_system_clipboard_text()?
        .filter(|text| !text.is_empty())
        .map(|text| {
            Clip::from_plain(
                normalize_newlines(&text)
                    .chars()
                    .map(Character::from)
                    .collect(),
            )
        }))
}

#[derive(Default)]
pub(crate) struct SystemClipboardCache {
    text: Option<String>,
    last_refreshed: Option<crate::time::Instant>,
    read_count: u32,
}

impl SystemClipboardCache {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn refresh(&mut self) {
        self.text = read_system_clipboard_text().ok().flatten();
        self.read_count += 1;
        self.last_refreshed = Some(crate::time::Instant::now());
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn store(&mut self, text: String) {
        self.text = Some(text);
        self.last_refreshed = Some(crate::time::Instant::now());
    }

    pub(crate) fn refresh_if_stale(&mut self) {
        let stale = self
            .last_refreshed
            .is_none_or(|t| t.elapsed() >= SYSTEM_CLIPBOARD_REFRESH_INTERVAL);
        if !stale {
            return;
        }
        self.text = read_system_clipboard_text().ok().flatten();
        self.read_count += 1;
        self.last_refreshed = Some(crate::time::Instant::now());
    }

    #[must_use]
    pub(crate) fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    #[cfg(test)]
    #[must_use]
    const fn read_count(&self) -> u32 {
        self.read_count
    }
}

pub(crate) struct ClipboardTooltip;

impl ClipboardTooltip {
    pub(crate) fn render(
        ring: &ClipboardRing,
        selected: usize,
        sys_clip: Option<&str>,
        layer: &mut Layer,
        editor_fg: Option<crate::color::Color>,
        editor_background: Option<crate::color::Color>,
    ) {
        if ring.is_empty() {
            return;
        }

        let content_width = TOOLTIP_MAX_WIDTH;
        let window_width = content_width + 2; // +2 for border

        let ring_rows = ring.len();
        let sys_rows = if sys_clip.is_some() { 2 } else { 0 }; // separator + entry
        let window_height = ring_rows + sys_rows + 2; // +2 for border

        let window =
            FloatingWindow::with_style(WindowPosition::Bottom, window_width, window_height, {
                let mut style = WindowStyle::new()
                    .with_border(true)
                    .with_reverse_video(false);
                if let Some(fg) = editor_fg {
                    style = style.with_fg(fg);
                }
                if let Some(bg) = editor_background {
                    style = style.with_bg(bg);
                }
                style
            });

        let mut content: Vec<Vec<Cell>> = Vec::new();

        for (i, entry) in ring.entries().iter().enumerate() {
            let is_selected = i == selected;
            let text: String = entry
                .text()
                .iter()
                .copied()
                .map(Character::to_char_lossy)
                .collect();
            let row = render_entry(
                &text,
                content_width,
                is_selected,
                editor_fg,
                editor_background,
            );
            content.push(row);
        }

        if let Some(clip_text) = sys_clip {
            // Separator line
            let sep = std::iter::repeat_n(
                Cell::from_char('─').with_colors(editor_fg, editor_background),
                content_width,
            )
            .collect::<Vec<_>>();
            content.push(sep);

            let label = format!(
                "sys: {}",
                clip_text.replace('\n', "\\n").replace('\t', "\\t")
            );
            let row = render_entry(&label, content_width, false, editor_fg, editor_background);
            content.push(row);
        }

        window.render_cells(layer, &content);
    }
}

fn render_entry(
    text: &str,
    max_width: usize,
    selected: bool,
    editor_fg: Option<crate::color::Color>,
    editor_background: Option<crate::color::Color>,
) -> Vec<Cell> {
    let display = truncate(text, max_width);

    // Selected entry: swap fg/bg for highlight. Normal: use theme colors.
    let (fg, bg) = if selected {
        (editor_background, editor_fg)
    } else {
        (editor_fg, editor_background)
    };

    let mut cells: Vec<Cell> = display
        .chars()
        .map(|c| Cell::from_char(c).with_colors(fg, bg))
        .collect();

    // Pad to full width so the highlight fills the row
    while cells.len() < max_width {
        cells.push(Cell::from_char(' ').with_colors(fg, bg));
    }

    cells
}

fn truncate(s: &str, max_width: usize) -> String {
    let s = s.replace('\n', "\\n").replace('\t', "\\t");
    if s.chars().count() <= max_width {
        s
    } else {
        let truncated: String = s.chars().take(max_width.saturating_sub(1)).collect();
        format!("{truncated}…")
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
