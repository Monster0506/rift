use crate::notification::{JobEventKind, MessageEntry, NotificationType};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfirmChoice {
    pub(crate) label: String,
    pub(crate) hotkey: Option<char>,
}

#[derive(Debug)]
pub(crate) enum PromptSpec {
    Input {
        prompt: String,
        default: String,
    },
    Select {
        prompt: String,
        items: Vec<String>,
    },
    Confirm {
        message: String,
        choices: Vec<ConfirmChoice>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PromptOutcome {
    Cancelled,
    Text(String),
    Choice(usize),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct MessageQuery {
    pub(crate) limit: Option<usize>,
    pub(crate) level: Option<NotificationType>,
    pub(crate) include_jobs: bool,
}

pub(crate) const fn entry_level(entry: &MessageEntry) -> NotificationType {
    match entry {
        MessageEntry::Notification { kind, .. } => *kind,
        MessageEntry::JobEvent { kind, .. } => match kind {
            JobEventKind::Error => NotificationType::Error,
            JobEventKind::Cancelled => NotificationType::Warning,
            JobEventKind::Finished => NotificationType::Success,
            JobEventKind::Started | JobEventKind::Progress(_) => NotificationType::Info,
        },
    }
}

pub(crate) const fn level_name(level: NotificationType) -> &'static str {
    match level {
        NotificationType::Info => "info",
        NotificationType::Warning => "warn",
        NotificationType::Error => "error",
        NotificationType::Success => "success",
    }
}

pub(crate) fn parse_level(name: &str) -> Option<NotificationType> {
    [
        NotificationType::Info,
        NotificationType::Warning,
        NotificationType::Error,
        NotificationType::Success,
    ]
    .into_iter()
    .find(|level| level_name(*level) == name)
}

pub(crate) fn select_messages(log: Vec<MessageEntry>, query: &MessageQuery) -> Vec<MessageEntry> {
    let mut entries: Vec<MessageEntry> = log
        .into_iter()
        .filter(|entry| {
            (query.include_jobs || matches!(entry, MessageEntry::Notification { .. }))
                && query.level.is_none_or(|level| entry_level(entry) == level)
        })
        .collect();
    if let Some(limit) = query.limit {
        entries.drain(..entries.len().saturating_sub(limit));
    }
    entries
}
