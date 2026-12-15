//! Notification system
//! Manages popup notifications for the user

use crate::error::ErrorSeverity;
use crate::time::{Instant, SystemTime};
use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

/// Maximum number of entries retained in the persistent message log.
/// Oldest entries are dropped once this cap is exceeded.
const MESSAGE_LOG_CAPACITY: usize = 500;

/// Types of notifications
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotificationType {
    /// Informational message
    Info,
    /// Warning message
    Warning,
    /// Error message
    Error,
    /// Success message
    Success,
}

impl NotificationType {
    #[must_use]
    pub(crate) const fn ttl(self) -> Duration {
        match self {
            Self::Error => Duration::from_secs(10),
            Self::Warning => Duration::from_secs(8),
            Self::Info => Duration::from_secs(5),
            Self::Success => Duration::from_secs(3),
        }
    }
}

impl From<ErrorSeverity> for NotificationType {
    fn from(severity: ErrorSeverity) -> Self {
        match severity {
            ErrorSeverity::Warning => Self::Warning,
            ErrorSeverity::Error => Self::Error,
            #[cfg(test)]
            ErrorSeverity::Info => Self::Info,
            #[cfg(test)]
            ErrorSeverity::Critical => Self::Error,
        }
    }
}

/// The kind of a job lifecycle event recorded in the message log
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobEventKind {
    Started,
    Progress(u32),
    Finished,
    Error,
    Cancelled,
}

/// A single entry in the persistent message log
#[derive(Debug, Clone)]
pub(crate) enum MessageEntry {
    /// A user-facing notification
    Notification {
        time: SystemTime,
        kind: NotificationType,
        message: String,
    },
    /// A job lifecycle event
    JobEvent {
        time: SystemTime,
        job_id: usize,
        kind: JobEventKind,
        /// Whether the job that emitted this is silent
        silent: bool,
        message: String,
    },
}

impl MessageEntry {
    #[must_use]
    pub(crate) const fn time(&self) -> SystemTime {
        match self {
            Self::Notification { time, .. } | Self::JobEvent { time, .. } => *time,
        }
    }
}

/// A single notification
#[derive(Debug, Clone)]
pub(crate) struct Notification {
    /// The message content
    pub(crate) message: String,
    /// The type/severity of the notification
    pub(crate) kind: NotificationType,
    /// When the notification was created
    timestamp: Instant,
    /// Optional time-to-live. If None, it persists until manually dismissed.
    pub(crate) ttl: Option<Duration>,
    #[cfg(feature = "plugins")]
    id: Option<String>,
}

impl Notification {
    /// Create a new notification
    fn new(kind: NotificationType, message: impl Into<String>, ttl: Option<Duration>) -> Self {
        Self {
            message: message.into(),
            kind,
            timestamp: Instant::now(),
            ttl,
            #[cfg(feature = "plugins")]
            id: None,
        }
    }

    /// When the notification first appeared.
    #[must_use]
    pub(crate) const fn shown_at(&self) -> Instant {
        self.timestamp
    }

    /// Check if the notification has expired
    #[must_use]
    fn is_expired(&self, now: Instant) -> bool {
        self.ttl
            .is_some_and(|ttl| now.duration_since(self.timestamp) >= ttl)
    }
}

/// A running, non-silent background job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JobActivity {
    pub(crate) name: &'static str,
    pub(crate) started: Instant,
    pub(crate) percent: Option<u32>,
}

/// Manages active notifications
pub(crate) struct NotificationManager {
    /// Active notifications
    notifications: Vec<Notification>,
    /// Dismissed notifications with their dismissal time, kept only while
    /// the dismissal animation plays.
    leaving: Vec<(Notification, Instant)>,
    jobs: BTreeMap<usize, JobActivity>,
    /// Monotonic generation counter for change detection
    pub(crate) generation: u64,
    /// Ring buffer log of recent messages and job events, capped at
    /// `MESSAGE_LOG_CAPACITY` entries.
    message_log: VecDeque<MessageEntry>,
    overlay_changed: bool,
    #[cfg(feature = "plugins")]
    failures: u64,
    #[cfg(feature = "plugins")]
    last_failure: Option<String>,
}

impl NotificationManager {
    /// Create a new notification manager
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            notifications: Vec::new(),
            leaving: Vec::new(),
            jobs: BTreeMap::new(),
            generation: 0,
            message_log: VecDeque::new(),
            overlay_changed: false,
            #[cfg(feature = "plugins")]
            failures: 0,
            #[cfg(feature = "plugins")]
            last_failure: None,
        }
    }

    pub(crate) fn notify(&mut self, kind: NotificationType, message: impl Into<String>) {
        self.add(kind, message, Some(kind.ttl()));
    }

    fn add(&mut self, kind: NotificationType, message: impl Into<String>, ttl: Option<Duration>) {
        let message: String = message.into();
        #[cfg(feature = "plugins")]
        if matches!(kind, NotificationType::Warning | NotificationType::Error) {
            self.failures += 1;
            self.last_failure = Some(message.clone());
        }
        self.push_log_entry(MessageEntry::Notification {
            time: SystemTime::now(),
            kind,
            message: message.clone(),
        });
        self.notifications
            .push(Notification::new(kind, message, ttl));
        self.overlay_changed = true;
        self.generation += 1;
    }

    #[cfg(feature = "plugins")]
    pub(crate) const fn failure_mark(&self) -> u64 {
        self.failures
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn failure_since(&self, mark: u64) -> Option<String> {
        if self.failures == mark {
            return None;
        }
        self.last_failure.clone()
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn notify_timed(
        &mut self,
        kind: NotificationType,
        message: impl Into<String>,
        ttl: Option<Duration>,
        id: Option<String>,
    ) {
        if let Some(id) = &id {
            self.notifications
                .retain(|n| n.id.as_deref() != Some(id.as_str()));
        }
        self.add(kind, message, ttl);
        if let Some(last) = self.notifications.last_mut() {
            last.id = id;
        }
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn log(&mut self, kind: NotificationType, message: impl Into<String>) {
        self.push_log_entry(MessageEntry::Notification {
            time: SystemTime::now(),
            kind,
            message: message.into(),
        });
        self.generation += 1;
    }

    pub(crate) fn log_job_event(
        &mut self,
        job_id: usize,
        kind: JobEventKind,
        silent: bool,
        message: impl Into<String>,
    ) {
        let entry = MessageEntry::JobEvent {
            time: SystemTime::now(),
            job_id,
            kind,
            silent,
            message: message.into(),
        };
        // Coalesce repeated progress ticks for the same job into the latest entry
        // instead of appending one per tick.
        if matches!(kind, JobEventKind::Progress(_)) {
            if let Some(last) = self.message_log.back_mut() {
                if matches!(
                    last,
                    MessageEntry::JobEvent { job_id: last_id, kind: JobEventKind::Progress(_), .. }
                        if *last_id == job_id
                ) {
                    *last = entry;
                    self.generation += 1;
                    return;
                }
            }
        }
        self.push_log_entry(entry);
        self.generation += 1;
    }

    /// Push an entry onto the log, dropping the oldest entry if over capacity.
    fn push_log_entry(&mut self, entry: MessageEntry) {
        if self.message_log.len() >= MESSAGE_LOG_CAPACITY {
            self.message_log.pop_front();
        }
        self.message_log.push_back(entry);
    }

    #[must_use]
    pub(crate) fn message_log(&self) -> Vec<MessageEntry> {
        self.message_log.iter().cloned().collect()
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) const fn is_empty(&self) -> bool {
        self.notifications.is_empty()
    }

    pub(crate) fn iter_active(&self) -> std::slice::Iter<'_, Notification> {
        self.notifications.iter()
    }

    /// Log entries can change without changing the visible notification overlay.
    pub(crate) const fn overlay_changed(&self) -> bool {
        self.overlay_changed
    }

    #[must_use]
    pub(crate) fn next_expiry(&self) -> Option<Instant> {
        self.notifications
            .iter()
            .filter_map(|n| n.ttl.map(|ttl| n.timestamp + ttl))
            .min()
    }

    /// Record that a render has completed.
    pub(crate) fn mark_rendered(&mut self) {
        self.overlay_changed = false;
    }

    /// Prune expired notifications
    pub(crate) fn prune_expired(&mut self) {
        let now = Instant::now();
        let old_len = self.leaving.len();
        self.leaving.extend(
            self.notifications
                .extract_if(.., |n| n.is_expired(now))
                .map(|n| (n, now)),
        );
        if self.leaving.len() != old_len {
            self.overlay_changed = true;
            self.generation += 1;
        }
    }

    /// Clear the last notification
    pub(crate) fn clear_last(&mut self) {
        if let Some(last) = self.notifications.pop() {
            self.leaving.push((last, Instant::now()));
            self.overlay_changed = true;
            self.generation += 1;
        }
    }

    /// Clear all notifications
    pub(crate) fn clear_all(&mut self) {
        if !self.notifications.is_empty() {
            let now = Instant::now();
            self.leaving
                .extend(self.notifications.drain(..).map(|n| (n, now)));
            self.overlay_changed = true;
            self.generation += 1;
        }
    }

    /// Dismissed notifications still animating out, oldest first.
    pub(crate) fn iter_leaving(&self) -> impl DoubleEndedIterator<Item = &(Notification, Instant)> {
        self.leaving.iter()
    }

    /// Forget dismissed notifications whose exit animation of `keep` has ended.
    pub(crate) fn prune_leaving(&mut self, now: Instant, keep: Duration) {
        let old_len = self.leaving.len();
        self.leaving
            .retain(|(_, dismissed)| now.saturating_duration_since(*dismissed) < keep);
        if self.leaving.len() != old_len {
            self.overlay_changed = true;
        }
    }

    pub(crate) fn job_started(&mut self, id: usize, name: &'static str) {
        self.jobs.insert(
            id,
            JobActivity {
                name,
                started: Instant::now(),
                percent: None,
            },
        );
        // A paint arms the deadline at which the indicator appears.
        self.overlay_changed = true;
    }

    pub(crate) fn job_progress(&mut self, id: usize, percent: u32) {
        if let Some(job) = self.jobs.get_mut(&id) {
            job.percent = Some(percent.min(100));
            self.overlay_changed = true;
        }
    }

    pub(crate) fn job_ended(&mut self, id: usize) {
        if self.jobs.remove(&id).is_some() {
            self.overlay_changed = true;
        }
    }

    /// Drop jobs whose worker exited without reporting completion.
    pub(crate) fn retain_jobs(&mut self, mut live: impl FnMut(usize) -> bool) {
        let old_len = self.jobs.len();
        self.jobs.retain(|id, _| live(*id));
        if self.jobs.len() != old_len {
            self.overlay_changed = true;
        }
    }

    pub(crate) fn jobs(&self) -> impl Iterator<Item = &JobActivity> {
        self.jobs.values()
    }
}

impl Default for NotificationManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
