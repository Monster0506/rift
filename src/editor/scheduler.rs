use super::super::split::window::WindowId;
use super::explorer::PendingExplorerPreview;
use crate::document::runtime::BufferKindId;
use crate::document::runtime::DocumentHandle;
use crate::document::DocumentId;
use crate::history::UndoTree;
use crate::job_manager::jobs::file_operations::FileSaveJob;
#[cfg(feature = "plugins")]
use crate::plugin::events::SaveHold;
use crate::time::{Instant, FRAME_INTERVAL};
#[cfg(feature = "plugins")]
use std::collections::HashSet;
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub(super) const SYNTAX_REPARSE_DEBOUNCE: Duration = Duration::from_millis(40);
pub(super) const SEARCH_REFRESH_DEBOUNCE: Duration = Duration::from_millis(40);
pub(super) const GIT_GUTTER_DEBOUNCE: Duration = Duration::from_millis(400);

pub(super) const KEY_SEQUENCE_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Default, PartialEq, Eq)]
pub(super) enum FrameRequest {
    #[default]
    None,
    Paint,
    Full,
}

pub(super) struct Scheduler {
    pub(super) frame_request: FrameRequest,
    pub(super) key_sequence_started_at: Option<Instant>,
    pub(super) deferred_keys: VecDeque<crate::key::Key>,
    pub(super) background_frame_pending: bool,
    pub(super) last_frame_at: Option<Instant>,
    /// The paint the last frame's animations asked for.
    pub(super) animation_at: Option<Instant>,
    pub(super) input_pace: crate::motion::InputPace,
    pub(super) syntax_reparse: Debounced<DocumentId>,
    pub(super) search_refresh: Option<Instant>,
    pub(super) git_gutter_diff: Debounced<DocumentId>,
    pub(super) explorer_preview: Option<PendingExplorerPreview>,
    pub(super) explorer_cursor_entry: Option<String>,
    pub(super) queued_file_saves: VecDeque<QueuedFileSave>,
    pub(super) running_file_saves: HashMap<usize, FileSaveRequest>,
    #[cfg(feature = "plugins")]
    pub(super) save_pre_in_progress: HashSet<DocumentId>,
    #[cfg(feature = "plugins")]
    pub(super) held_saves: HashMap<DocumentId, HeldSave>,
    #[cfg(feature = "lsp")]
    pub(super) code_actions: Vec<serde_json::Value>,
}

#[cfg(feature = "plugins")]
pub(super) struct HeldSave {
    pub(super) hold: SaveHold,
    pub(super) handle: DocumentHandle,
    pub(super) kind: BufferKindId,
    pub(super) source_path: Option<PathBuf>,
    pub(super) path: Option<PathBuf>,
    pub(super) force: bool,
    pub(super) quit: Option<SaveQuit>,
    pub(super) expires_at: Instant,
}

pub(super) struct SaveQuit {
    pub(super) handle: DocumentHandle,
    pub(super) window: WindowId,
    pub(super) message: Option<String>,
}

pub(super) struct FileSaveRequest {
    pub(super) handle: DocumentHandle,
    pub(super) kind: BufferKindId,
    pub(super) destination: PathBuf,
    pub(super) quit: Option<WindowId>,
    pub(super) run_hooks: bool,
    pub(super) detached_history: Option<Arc<UndoTree>>,
}

impl FileSaveRequest {
    pub(super) fn conflicts_with(&self, other: &Self) -> bool {
        self.handle == other.handle || self.destination == other.destination
    }
}

pub(super) struct QueuedFileSave {
    pub(super) job: FileSaveJob,
    pub(super) request: FileSaveRequest,
}

impl Scheduler {
    pub(super) fn new() -> Self {
        Self {
            key_sequence_started_at: None,
            deferred_keys: VecDeque::new(),
            frame_request: FrameRequest::None,
            background_frame_pending: false,
            last_frame_at: None,
            animation_at: None,
            input_pace: crate::motion::InputPace::default(),
            syntax_reparse: Debounced::new(SYNTAX_REPARSE_DEBOUNCE),
            search_refresh: None,
            git_gutter_diff: Debounced::new(GIT_GUTTER_DEBOUNCE),
            explorer_preview: None,
            explorer_cursor_entry: None,
            queued_file_saves: VecDeque::new(),
            running_file_saves: HashMap::new(),
            #[cfg(feature = "plugins")]
            save_pre_in_progress: HashSet::new(),
            #[cfg(feature = "plugins")]
            held_saves: HashMap::new(),
            #[cfg(feature = "lsp")]
            code_actions: Vec::new(),
        }
    }

    fn key_sequence_deadline(&self) -> Option<Instant> {
        self.key_sequence_started_at
            .map(|start| start + KEY_SEQUENCE_TIMEOUT)
    }

    pub(super) fn key_sequence_expired(&self, now: Instant) -> bool {
        self.key_sequence_deadline()
            .is_some_and(|deadline| deadline <= now)
    }

    pub(super) fn background_frame_delay(&self, now: Instant) -> Option<Duration> {
        self.background_frame_pending.then(|| {
            self.last_frame_at.map_or(Duration::ZERO, |last| {
                FRAME_INTERVAL.saturating_sub(now.saturating_duration_since(last))
            })
        })
    }

    pub(super) fn next_deadline(
        &self,
        active_document: DocumentId,
        now: Instant,
    ) -> Option<Instant> {
        let deadlines = [
            self.syntax_reparse.next_deadline(),
            self.search_refresh,
            self.git_gutter_diff.deadline(active_document),
            self.key_sequence_deadline(),
            self.background_frame_delay(now).map(|delay| now + delay),
            self.animation_at,
        ]
        .into_iter()
        .flatten();
        #[cfg(feature = "plugins")]
        let deadlines = deadlines.chain(self.held_saves.values().map(|save| save.expires_at));
        deadlines.min()
    }

    pub(super) fn forget_document(&mut self, id: DocumentId) {
        self.syntax_reparse.cancel(id);
        self.git_gutter_diff.cancel(id);
        #[cfg(feature = "plugins")]
        self.held_saves.remove(&id);
    }
}

pub(super) struct Debounced<K> {
    delay: Duration,
    slots: HashMap<K, Slot>,
}

#[derive(Default)]
struct Slot {
    deadline: Option<Instant>,
    job: Option<usize>,
}

impl<K: Copy + Eq + Hash> Debounced<K> {
    pub(super) fn new(delay: Duration) -> Self {
        Self {
            delay,
            slots: HashMap::new(),
        }
    }

    pub(super) fn arm(&mut self, key: K, now: Instant) {
        self.slots.entry(key).or_default().deadline = Some(now + self.delay);
    }

    pub(super) fn is_armed(&self, key: K) -> bool {
        self.deadline(key).is_some()
    }

    pub(super) fn deadline(&self, key: K) -> Option<Instant> {
        self.slots.get(&key).and_then(|slot| slot.deadline)
    }

    pub(super) fn is_due(&self, key: K, now: Instant) -> bool {
        self.deadline(key).is_some_and(|deadline| now >= deadline)
    }

    pub(super) fn due(&self, now: Instant) -> Vec<K> {
        self.slots
            .iter()
            .filter(|(_, slot)| slot.deadline.is_some_and(|deadline| now >= deadline))
            .map(|(key, _)| *key)
            .collect()
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.slots.values().filter_map(|slot| slot.deadline).min()
    }

    pub(super) fn start(&mut self, key: K, job: usize) {
        let slot = self.slots.entry(key).or_default();
        slot.deadline = None;
        slot.job = Some(job);
    }

    #[cfg(feature = "treesitter")]
    pub(super) fn running(&self, key: K) -> Option<usize> {
        self.slots.get(&key).and_then(|slot| slot.job)
    }

    pub(super) fn finish(&mut self, key: K, job: usize) {
        let Some(slot) = self.slots.get_mut(&key) else {
            return;
        };
        if slot.job == Some(job) {
            slot.job = None;
        }
        if slot.deadline.is_none() && slot.job.is_none() {
            self.slots.remove(&key);
        }
    }

    pub(super) fn cancel(&mut self, key: K) -> Option<usize> {
        self.slots.remove(&key).and_then(|slot| slot.job)
    }
}

#[cfg(test)]
#[path = "scheduler_tests.rs"]
mod scheduler_tests;
