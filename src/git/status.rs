//! Parses `git status --porcelain=v2 --branch --untracked-files=all` output without subprocesses.

use std::path::PathBuf;

/// Ahead/behind + identity of the current branch, from the `# branch.*`
/// header lines porcelain v2 emits when invoked with `--branch`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct BranchInfo {
    /// HEAD commit. `None` on a fresh repo with no commits yet (`(initial)`).
    pub(crate) oid: Option<String>,
    /// Current branch name. `None` in detached-HEAD state.
    pub(crate) head: Option<String>,
    /// Configured upstream ref, if any.
    pub(crate) upstream: Option<String>,
    pub(crate) ahead: u32,
    pub(crate) behind: u32,
}

/// One side (`X` = index-vs-HEAD, `Y` = worktree-vs-index) of a changed entry's status code. Also reused for unmerged entries' `XY`, where the only letters git emits are `U`/`A`/`D`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileState {
    Unmodified,
    Modified,
    TypeChanged,
    Added,
    Deleted,
    Renamed,
    Copied,
    UpdatedUnmerged,
}

impl FileState {
    const fn from_char(c: u8) -> Option<Self> {
        match c {
            b'.' => Some(Self::Unmodified),
            b'M' => Some(Self::Modified),
            b'T' => Some(Self::TypeChanged),
            b'A' => Some(Self::Added),
            b'D' => Some(Self::Deleted),
            b'R' => Some(Self::Renamed),
            b'C' => Some(Self::Copied),
            b'U' => Some(Self::UpdatedUnmerged),
            _ => None,
        }
    }
}

/// What kind of porcelain-v2 record produced a [`StatusEntry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EntryKind {
    /// `1 ...` ordinary changed entry.
    Ordinary,
    /// `2 ...` renamed or copied entry. `score` is e.g. `"R100"`/`"C75"`.
    RenamedOrCopied { score: String },
    /// `u ...` unmerged (conflicted) entry.
    Unmerged,
    /// `? ...` untracked path.
    Untracked,
    /// `! ...` ignored path (only emitted with `--ignored`).
    Ignored,
}

/// One file-level record from a porcelain v2 status listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatusEntry {
    pub(crate) path: PathBuf,
    /// Previous path, populated only for a rename/copy record.
    pub(crate) orig_path: Option<PathBuf>,
    /// `X`: staged (index-vs-HEAD) state. `Unmodified` for untracked/ignored.
    pub(crate) index_state: FileState,
    /// `Y`: unstaged (worktree-vs-index) state. `Unmodified` for untracked/ignored.
    pub(crate) worktree_state: FileState,
    pub(crate) kind: EntryKind,
}

impl StatusEntry {
    #[must_use]
    pub(crate) const fn is_untracked(&self) -> bool {
        matches!(self.kind, EntryKind::Untracked)
    }

    #[must_use]
    const fn is_ignored(&self) -> bool {
        matches!(self.kind, EntryKind::Ignored)
    }

    #[must_use]
    pub(crate) const fn is_unmerged(&self) -> bool {
        matches!(self.kind, EntryKind::Unmerged)
    }

    /// Whether this entry belongs under a status buffer's "Staged" section.
    #[must_use]
    pub(crate) fn is_staged(&self) -> bool {
        !self.is_untracked()
            && !self.is_ignored()
            && !self.is_unmerged()
            && self.index_state != FileState::Unmodified
    }

    /// Whether this entry belongs under a status buffer's "Unstaged" section.
    #[must_use]
    pub(crate) fn is_unstaged(&self) -> bool {
        !self.is_untracked()
            && !self.is_ignored()
            && !self.is_unmerged()
            && self.worktree_state != FileState::Unmodified
    }
}

/// A fully parsed `git status --porcelain=v2 --branch` listing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct StatusSnapshot {
    pub(crate) branch: BranchInfo,
    pub(crate) entries: Vec<StatusEntry>,
}

/// Parse porcelain v2 stdout. Malformed or unrecognized lines are skipped rather than failing the whole parse: status output is advisory, and one unexpected line from a newer/older git shouldn't blank the buffer.
#[must_use]
pub(crate) fn parse_status(input: &str) -> StatusSnapshot {
    let mut snapshot = StatusSnapshot::default();

    for line in input.lines() {
        if let Some(rest) = line.strip_prefix("# branch.") {
            parse_branch_header(rest, &mut snapshot.branch);
        } else if let Some(entry) = parse_entry_line(line) {
            snapshot.entries.push(entry);
        }
    }

    snapshot
}

pub(crate) fn parse_status_exact(input: &str) -> Option<StatusSnapshot> {
    input
        .lines()
        .all(|line| line.is_empty() || line.starts_with("# ") || parse_entry_line(line).is_some())
        .then(|| parse_status(input))
}

fn parse_branch_header(rest: &str, branch: &mut BranchInfo) {
    let Some((key, value)) = rest.split_once(' ') else {
        return;
    };
    match key {
        "oid" => branch.oid = (value != "(initial)").then(|| value.to_string()),
        "head" => branch.head = (value != "(detached)").then(|| value.to_string()),
        "upstream" => branch.upstream = Some(value.to_string()),
        "ab" => {
            // "+<ahead> -<behind>"
            for part in value.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    branch.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    branch.behind = n.parse().unwrap_or(0);
                }
            }
        }
        _ => {}
    }
}

fn parse_entry_line(line: &str) -> Option<StatusEntry> {
    let mut fields = line.splitn(2, ' ');
    let tag = fields.next()?;
    let rest = fields.next().unwrap_or("");

    match tag {
        "1" => parse_ordinary(rest),
        "2" => parse_renamed(rest),
        "u" => parse_unmerged(rest),
        "?" => Some(bare_entry(rest, EntryKind::Untracked)),
        "!" => Some(bare_entry(rest, EntryKind::Ignored)),
        _ => None,
    }
}

fn bare_entry(path: &str, kind: EntryKind) -> StatusEntry {
    StatusEntry {
        path: PathBuf::from(super::decoded_path(path).as_ref()),
        orig_path: None,
        index_state: FileState::Unmodified,
        worktree_state: FileState::Unmodified,
        kind,
    }
}

/// Split off `count` leading space-delimited fixed fields, returning them
/// plus whatever remains (the path, or `path\torigPath` for renames).
fn split_fixed_fields(rest: &str, count: usize) -> Option<(Vec<&str>, &str)> {
    let mut fields = Vec::with_capacity(count);
    let mut remainder = rest;
    for _ in 0..count {
        let (field, tail) = remainder.split_once(' ')?;
        fields.push(field);
        remainder = tail;
    }
    Some((fields, remainder))
}

fn parse_xy(xy: &str) -> Option<(FileState, FileState)> {
    let bytes = xy.as_bytes();
    if bytes.len() != 2 {
        return None;
    }
    Some((
        FileState::from_char(bytes[0])?,
        FileState::from_char(bytes[1])?,
    ))
}

fn parse_ordinary(rest: &str) -> Option<StatusEntry> {
    // XY sub mH mI mW hH hI path
    let (fields, path) = split_fixed_fields(rest, 7)?;
    let (index_state, worktree_state) = parse_xy(fields[0])?;
    Some(StatusEntry {
        path: PathBuf::from(super::decoded_path(path).as_ref()),
        orig_path: None,
        index_state,
        worktree_state,
        kind: EntryKind::Ordinary,
    })
}

fn parse_renamed(rest: &str) -> Option<StatusEntry> {
    // XY sub mH mI mW hH hI Xscore path\torigPath
    let (fields, tail) = split_fixed_fields(rest, 8)?;
    let (index_state, worktree_state) = parse_xy(fields[0])?;
    let score = fields[7].to_string();
    let (path, orig_path) = tail.split_once('\t')?;
    Some(StatusEntry {
        path: PathBuf::from(super::decoded_path(path).as_ref()),
        orig_path: Some(PathBuf::from(super::decoded_path(orig_path).as_ref())),
        index_state,
        worktree_state,
        kind: EntryKind::RenamedOrCopied { score },
    })
}

fn parse_unmerged(rest: &str) -> Option<StatusEntry> {
    // XY sub m1 m2 m3 mW h1 h2 h3 path
    let (fields, path) = split_fixed_fields(rest, 9)?;
    let (index_state, worktree_state) = parse_xy(fields[0])?;
    Some(StatusEntry {
        path: PathBuf::from(super::decoded_path(path).as_ref()),
        orig_path: None,
        index_state,
        worktree_state,
        kind: EntryKind::Unmerged,
    })
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod status_tests;
