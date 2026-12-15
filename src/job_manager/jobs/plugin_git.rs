use crate::error::{ErrorType, RiftError};
use crate::git::blame::BlameLine;
use crate::git::diff::{filter_hunk_to_lines, parse_unified_diff_exact, DiffLineKind, Hunk};
use crate::git::log::CommitSummary;
use crate::git::query::{GitOutput, GitQuery, GitView};
use crate::git::status::BranchInfo;
use crate::git::status::StatusSnapshot;
use crate::job_manager::{CancellationSignal, Job, JobMessage, JobPayload, JobRef, JobTarget};
use crate::plugin::PluginGeneration;
use crossbeam_channel::Sender;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug)]
pub(crate) struct PluginGitRequest {
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) path: Option<PathBuf>,
    pub(crate) command: PluginGitCommand,
}

#[derive(Debug)]
pub(crate) enum PluginGitCommand {
    Root,
    Branch,
    Status {
        ignored: bool,
    },
    Hunks {
        staged: bool,
        context: u32,
        untracked: bool,
    },
    Apply {
        hunk: Arc<PluginGitHunk>,
        selected: Option<HashSet<usize>>,
        cached: bool,
        reverse: bool,
    },
    Blame {
        row: u32,
        rev: Option<String>,
    },
    Log {
        limit: Option<u32>,
        rev: Option<String>,
    },
    Run(Vec<String>),
}

#[derive(Debug)]
pub(crate) struct PluginGitHunk {
    pub(crate) root: Arc<Path>,
    pub(crate) path: PathBuf,
    pub(crate) staged: bool,
    pub(crate) hunk: Hunk,
    create: Option<Arc<str>>,
    delete: Option<Arc<str>>,
}

#[derive(Debug)]
pub(crate) enum PluginGitOutput {
    Root(PathBuf),
    Branch(BranchInfo),
    Status {
        snapshot: StatusSnapshot,
        head_subject: Option<String>,
    },
    Log(Vec<CommitSummary>),
    Hunks(Vec<PluginGitHunk>),
    Blame(BlameLine),
    Query(GitOutput),
    Applied,
}

#[derive(Debug)]
pub struct PluginGitResult {
    pub(crate) callback: u64,
    pub(crate) owner: Option<PluginGeneration>,
    pub(crate) result: Result<PluginGitOutput, String>,
}

impl JobPayload for PluginGitResult {
    fn apply(self: Box<Self>, editor: &mut dyn JobTarget, job: JobRef) {
        editor.apply_plugin_git(job.id, *self);
    }
}

#[derive(Debug)]
pub(crate) struct PluginGitJob {
    callback: u64,
    owner: Option<PluginGeneration>,
    request: PluginGitRequest,
}

impl PluginGitJob {
    pub(crate) const fn new(
        callback: u64,
        owner: Option<PluginGeneration>,
        request: PluginGitRequest,
    ) -> Self {
        Self {
            callback,
            owner,
            request,
        }
    }

    pub(crate) fn execute(self) -> PluginGitResult {
        PluginGitResult {
            callback: self.callback,
            owner: self.owner,
            result: self.request.run().map_err(|error| error.to_string()),
        }
    }
}

impl Job for PluginGitJob {
    fn name(&self) -> &'static str {
        "git"
    }

    fn is_silent(&self) -> bool {
        true
    }

    fn run(self: Box<Self>, id: usize, sender: Sender<JobMessage>, signal: CancellationSignal) {
        if !signal.is_cancelled() {
            crate::job_manager::send_job_result(&sender, id, Box::new(self.execute()));
        }
    }
}

impl PluginGitRequest {
    fn run(self) -> Result<PluginGitOutput, RiftError> {
        use PluginGitCommand as Command;
        if let Command::Apply {
            hunk,
            selected,
            cached,
            reverse,
        } = &self.command
        {
            apply(hunk, selected.as_ref(), *cached, *reverse)?;
            return Ok(PluginGitOutput::Applied);
        }
        let start = if matches!(self.command, Command::Root) {
            self.path.as_ref().or(self.cwd.as_ref())
        } else {
            self.cwd
                .as_ref()
                .or_else(|| self.path.as_ref().filter(|p| p.is_absolute()))
        };
        let start = start.map_or_else(|| Path::new("."), PathBuf::as_path);
        let directory = if start.is_dir() {
            start
        } else {
            start
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
        };
        let root = crate::git::discover_repo(directory)?.root;
        if matches!(self.command, Command::Root) {
            return Ok(PluginGitOutput::Root(root));
        }
        let path = self
            .path
            .as_deref()
            .map(|path| relative_path(&root, path))
            .transpose()?;
        run_in_repo(self.command, root, path)
    }
}

fn run_in_repo(
    command: PluginGitCommand,
    root: PathBuf,
    path: Option<String>,
) -> Result<PluginGitOutput, RiftError> {
    use PluginGitCommand as Command;
    match command {
        Command::Root | Command::Apply { .. } => unreachable!(),
        Command::Branch => {
            let output = query(&root, GitView::Status, ["status", "--untracked-files=no"])?;
            let GitOutput::Status { snapshot, .. } = output else {
                unreachable!()
            };
            Ok(PluginGitOutput::Branch(snapshot.branch))
        }
        Command::Status { ignored } => {
            let mut args = vec!["status".into()];
            if ignored {
                args.push("--ignored".into());
            }
            append_path(&mut args, path.as_deref());
            let output = query(&root, GitView::Status, args)?;
            let GitOutput::Status {
                snapshot,
                head_subject,
            } = output
            else {
                unreachable!()
            };
            Ok(PluginGitOutput::Status {
                snapshot,
                head_subject,
            })
        }
        Command::Hunks {
            staged,
            context,
            untracked,
        } => hunks(root, path.as_deref(), staged, context, untracked).map(PluginGitOutput::Hunks),
        Command::Blame { row, rev } => {
            let path = path.ok_or_else(|| error("git blame needs a file path"))?;
            let mut args = vec!["blame".to_owned(), format!("-L{row},{row}")];
            args.extend(rev);
            args.extend(["--".into(), path]);
            let output = query(&root, GitView::Blame, args)?;
            let GitOutput::Blame(lines) = output else {
                unreachable!()
            };
            lines
                .into_iter()
                .next()
                .map(PluginGitOutput::Blame)
                .ok_or_else(|| error("git blame returned no line"))
        }
        Command::Log { limit, rev } => {
            let mut args = vec!["log".into()];
            if let Some(limit) = limit {
                args.push(format!("--max-count={limit}"));
            }
            args.extend(rev);
            append_path(&mut args, path.as_deref());
            let output = query(&root, GitView::Log, args)?;
            let GitOutput::Log(commits) = output else {
                unreachable!()
            };
            Ok(PluginGitOutput::Log(commits))
        }
        Command::Run(args) => {
            let query = GitQuery::new(args);
            let output = crate::git::query::run(&root, &query, query.view())?;
            match output {
                GitOutput::Text {
                    text,
                    success: false,
                } => Err(error(format!(
                    "git {} failed: {}",
                    query.label(),
                    text.trim()
                ))),
                output => Ok(PluginGitOutput::Query(output)),
            }
        }
    }
}

fn query<I, S>(root: &Path, view: GitView, args: I) -> Result<GitOutput, RiftError>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    crate::git::query::run_typed(root, &GitQuery::new(args), view)
}

fn relative_path(root: &Path, path: &Path) -> Result<String, RiftError> {
    let relative = if path.is_absolute() {
        path.strip_prefix(root).map_err(|_| {
            error(format!(
                "{} is outside repository {}",
                path.display(),
                root.display()
            ))
        })?
    } else {
        path
    };
    let path = relative
        .to_str()
        .ok_or_else(|| error("Git path is not valid UTF-8"))?;
    let path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    Ok(if path.is_empty() { ".".into() } else { path })
}

fn append_path(args: &mut Vec<String>, path: Option<&str>) {
    if let Some(path) = path {
        args.extend(["--".into(), format!(":(literal){path}")]);
    }
}

fn hunks(
    root: PathBuf,
    path: Option<&str>,
    staged: bool,
    context: u32,
    untracked: bool,
) -> Result<Vec<PluginGitHunk>, RiftError> {
    let context = format!("--unified={context}");
    let mut args = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-renames",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        &context,
    ];
    let literal;
    if untracked {
        let path = path.ok_or_else(|| error("untracked hunks need a file path"))?;
        args.extend(["--no-index", "--", "/dev/null", path]);
    } else {
        if staged {
            args.push("--cached");
        }
        if let Some(path) = path {
            literal = format!(":(literal){path}");
            args.extend(["--", &literal]);
        }
    }
    let out = crate::git::run(&root, &args)?;
    if !out.success && (!untracked || out.stdout.is_empty()) {
        return Err(error(format!("git diff failed: {}", out.stderr.trim())));
    }
    let files = parse_unified_diff_exact(&out.stdout)
        .ok_or_else(|| error("could not parse git diff output"))?;
    let root: Arc<Path> = Arc::from(root);
    let mut hunks = Vec::new();
    for file in files {
        if file.hunks.is_empty() {
            continue;
        }
        let create = file
            .old_path
            .is_none()
            .then(|| mode(file.new_mode.as_deref()));
        let delete = file
            .new_path
            .is_none()
            .then(|| mode(file.old_mode.as_deref()));
        let path = file
            .new_path
            .or(file.old_path)
            .ok_or_else(|| error("git diff hunk has no file path"))?;
        hunks.extend(file.hunks.into_iter().map(|hunk| PluginGitHunk {
            root: Arc::clone(&root),
            path: path.clone(),
            staged,
            hunk,
            create: create.clone(),
            delete: delete.clone(),
        }));
    }
    Ok(hunks)
}

fn mode(value: Option<&str>) -> Arc<str> {
    Arc::from(value.unwrap_or("100644"))
}

fn apply(
    entry: &PluginGitHunk,
    selected: Option<&HashSet<usize>>,
    cached: bool,
    reverse: bool,
) -> Result<(), RiftError> {
    let mut reversed;
    let (hunk, create, delete) = if reverse {
        reversed = entry.hunk.clone();
        std::mem::swap(&mut reversed.old_start, &mut reversed.new_start);
        std::mem::swap(&mut reversed.old_lines, &mut reversed.new_lines);
        for line in &mut reversed.lines {
            line.kind = match line.kind {
                DiffLineKind::Addition => DiffLineKind::Deletion,
                DiffLineKind::Deletion => DiffLineKind::Addition,
                DiffLineKind::Context => DiffLineKind::Context,
            };
        }
        (&reversed, entry.delete.as_deref(), entry.create.as_deref())
    } else {
        (
            &entry.hunk,
            entry.create.as_deref(),
            entry.delete.as_deref(),
        )
    };
    let filtered;
    let hunk = if let Some(selected) = selected {
        filtered = filter_hunk_to_lines(hunk, selected);
        &filtered
    } else {
        hunk
    };
    let delete = delete.filter(|_| hunk.new_lines == 0);
    let path = entry
        .path
        .to_str()
        .ok_or_else(|| error("Git path is not valid UTF-8"))?;
    crate::git::apply::apply_file_hunk(&entry.root, path, hunk, create, delete, cached)
}

fn error(message: impl Into<String>) -> RiftError {
    RiftError::new(ErrorType::Execution, "PLUGIN_GIT_FAILED", message.into())
}
