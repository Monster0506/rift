use crate::document::DocumentId;
use crate::git::query::{GitOutput, GitQuery, GitView};
use crate::job_manager::{CancellationSignal, Job, JobMessage, JobPayload, JobRef, JobTarget};
use crossbeam_channel::Sender;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

#[cfg(feature = "plugins")]
#[path = "plugin_git.rs"]
mod plugin_git;
#[cfg(feature = "plugins")]
pub(crate) use plugin_git::PluginGitResult;
#[cfg(feature = "plugins")]
pub(crate) use plugin_git::{
    PluginGitCommand, PluginGitHunk, PluginGitJob, PluginGitOutput, PluginGitRequest,
};

#[derive(Debug, Clone)]
pub(crate) enum GitSink {
    Open,
    Refresh(DocumentId),
    StatusHunks {
        doc: DocumentId,
        path: PathBuf,
        staged_side: bool,
    },
    CommitBody {
        doc: DocumentId,
        sha: String,
    },
}

impl GitSink {
    pub(crate) const fn doc(&self) -> Option<DocumentId> {
        match self {
            Self::Open => None,
            Self::Refresh(doc) | Self::StatusHunks { doc, .. } | Self::CommitBody { doc, .. } => {
                Some(*doc)
            }
        }
    }

    pub(crate) const fn domain(&self, view: GitView) -> Option<crate::job_manager::AsyncOpDomain> {
        use crate::job_manager::AsyncOpDomain;
        match self {
            Self::Open => None,
            Self::Refresh(_) => match view {
                GitView::Status => Some(AsyncOpDomain::GitStatus),
                GitView::Log | GitView::Show => Some(AsyncOpDomain::GitLog),
                GitView::Blame => Some(AsyncOpDomain::GitBlame),
                GitView::Text => Some(AsyncOpDomain::GitOutput),
                GitView::Diff => None,
            },
            Self::StatusHunks { .. } => Some(AsyncOpDomain::GitDiff),
            Self::CommitBody { .. } => Some(AsyncOpDomain::GitShow),
        }
    }
}

#[derive(Debug)]
pub struct GitResult {
    pub(crate) repo_root: PathBuf,
    pub(crate) query: GitQuery,
    pub(crate) view: GitView,
    pub(crate) sink: GitSink,
    pub(crate) output: GitOutput,
}
impl JobPayload for GitResult {
    fn apply(self: Box<Self>, editor: &mut dyn JobTarget, job: JobRef) {
        editor.apply_git(job.id, job.token, *self);
    }
}

#[derive(Debug)]
pub(crate) struct GitJob {
    repo_root: PathBuf,
    query: GitQuery,
    view: GitView,
    sink: GitSink,
}

impl GitJob {
    #[must_use]
    pub(crate) const fn new(
        repo_root: PathBuf,
        query: GitQuery,
        view: GitView,
        sink: GitSink,
    ) -> Self {
        Self {
            repo_root,
            query,
            view,
            sink,
        }
    }
}

impl Job for GitJob {
    fn name(&self) -> &'static str {
        "git"
    }

    fn target_document_id(&self) -> Option<DocumentId> {
        self.sink.doc()
    }

    fn target_domain(&self) -> Option<crate::job_manager::AsyncOpDomain> {
        self.sink.domain(self.view)
    }

    fn run(self: Box<Self>, id: usize, sender: Sender<JobMessage>, signal: CancellationSignal) {
        if signal.is_cancelled() {
            return;
        }
        match crate::git::query::run(&self.repo_root, &self.query, self.view) {
            Ok(output) => {
                let result = Box::new(GitResult {
                    repo_root: self.repo_root,
                    query: self.query,
                    view: self.view,
                    sink: self.sink,
                    output,
                });
                crate::job_manager::send_job_result(&sender, id, result);
            }
            Err(e) => {
                let _ = sender.send(JobMessage::Error(id, e));
            }
        }
    }

    fn is_silent(&self) -> bool {
        true
    }
}

/// Result of a `GitGutterDiffJob`: fresh gutter signs for `doc_id`, tagged with the buffer revision they were computed from so a stale result (the buffer changed again while this job was running) can be discarded.
#[derive(Debug)]
pub struct GitGutterDiffResult {
    pub(crate) doc_id: DocumentId,
    pub(crate) revision: u64,
    pub(crate) signs: Vec<(usize, crate::git::diff::GutterSignKind)>,
}
impl JobPayload for GitGutterDiffResult {
    fn apply(self: Box<Self>, editor: &mut dyn JobTarget, job: JobRef) {
        editor.apply_git_gutter(job.id, job.token, *self);
    }
}

#[derive(Debug)]
pub(crate) struct GutterSource {
    pub(crate) path: PathBuf,
    root: OnceLock<Option<PathBuf>>,
}

impl GutterSource {
    pub(crate) fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            root: OnceLock::new(),
        }
    }

    pub(crate) fn outside_repo(&self) -> bool {
        matches!(self.root.get(), Some(None))
    }

    fn repo_root(&self) -> Option<&Path> {
        self.root
            .get_or_init(|| {
                let repo = crate::git::discover_repo(self.path.parent()?).ok()?;
                // Use the same Windows path prefix as Document::path.
                Some(crate::fs_backend::backend().canonicalize(&repo.root))
            })
            .as_deref()
    }
}

/// Diff a snapshot of the live buffer against the Git index.
#[derive(Debug)]
pub(crate) struct GitGutterDiffJob {
    doc_id: DocumentId,
    revision: u64,
    source: Arc<GutterSource>,
    buffer: crate::buffer::rope::PieceTable,
}

impl GitGutterDiffJob {
    #[must_use]
    pub(crate) const fn new(
        doc_id: DocumentId,
        revision: u64,
        source: Arc<GutterSource>,
        buffer: crate::buffer::rope::PieceTable,
    ) -> Self {
        Self {
            doc_id,
            revision,
            source,
            buffer,
        }
    }
}

impl Job for GitGutterDiffJob {
    fn name(&self) -> &'static str {
        "git-gutter-diff"
    }

    fn target_document_id(&self) -> Option<crate::document::DocumentId> {
        Some(self.doc_id)
    }

    fn target_domain(&self) -> Option<crate::job_manager::AsyncOpDomain> {
        Some(crate::job_manager::AsyncOpDomain::GitGutter)
    }
    fn run(self: Box<Self>, id: usize, sender: Sender<JobMessage>, signal: CancellationSignal) {
        if signal.is_cancelled() {
            return;
        }

        let empty = || GitGutterDiffResult {
            doc_id: self.doc_id,
            revision: self.revision,
            signs: Vec::new(),
        };
        let Some((root, relative)) = self.source.repo_root().and_then(|root| {
            self.source
                .path
                .strip_prefix(root)
                .ok()
                .map(|path| (root, path))
        }) else {
            crate::job_manager::send_job_result(&sender, id, Box::new(empty()));
            return;
        };
        if signal.is_cancelled() {
            return;
        }
        // Git index paths always use forward slashes, including on Windows.
        let index_arg = format!(":{}", relative.to_string_lossy().replace('\\', "/"));
        let index_content = match crate::git::run(root, &["show", &index_arg]) {
            Ok(out) if out.success => out.stdout,
            _ => {
                crate::job_manager::send_job_result(&sender, id, Box::new(empty()));
                return;
            }
        };
        if signal.is_cancelled() {
            return;
        }

        let buffer_text: String = self
            .buffer
            .iter()
            .map(crate::character::Character::to_char_lossy)
            .collect();
        let index_tmp = match tempfile_write(&index_content) {
            Ok(f) => f,
            Err(e) => {
                let _ = sender.send(JobMessage::Error(id, e));
                return;
            }
        };
        let buffer_tmp = match tempfile_write(&buffer_text) {
            Ok(f) => f,
            Err(e) => {
                let _ = sender.send(JobMessage::Error(id, e));
                return;
            }
        };

        let index_path = index_tmp.to_string_lossy().into_owned();
        let buffer_path = buffer_tmp.to_string_lossy().into_owned();
        let diff_out = crate::git::run(
            root,
            &[
                "diff",
                "--no-ext-diff",
                "--no-index",
                "-U0",
                &index_path,
                &buffer_path,
            ],
        );
        let _ = std::fs::remove_file(&index_tmp);
        let _ = std::fs::remove_file(&buffer_tmp);

        // `git diff --no-index` exits 1 (not a failure) when there IS a
        // difference, so read stdout regardless of `success`.
        let stdout = match diff_out {
            Ok(out) => out.stdout,
            Err(e) => {
                let _ = sender.send(JobMessage::Error(id, e));
                return;
            }
        };
        let files = crate::git::diff::parse_unified_diff(&stdout);
        let signs = files
            .first()
            .map_or_default(|f| crate::git::diff::classify_gutter_signs(&f.hunks));

        let result = Box::new(GitGutterDiffResult { signs, ..empty() });
        crate::job_manager::send_job_result(&sender, id, result);
    }

    fn is_silent(&self) -> bool {
        true
    }
}

/// Write `content` to a fresh temp file, returning its path. Named oddly-but-clearly `tempfile_write` to avoid confusion with the `tempfile` dev-dependency crate (unavailable in non-test builds; this is hand-rolled).
fn tempfile_write(content: &str) -> Result<PathBuf, crate::error::RiftError> {
    let dir = std::env::temp_dir();
    let unique = format!(
        "rift-gutter-diff-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    );
    let path = dir.join(unique);
    std::fs::write(&path, content)?;
    Ok(path)
}
