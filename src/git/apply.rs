//! Patch synthesis and hunk-level `git apply` invocation for staging/unstaging individual hunks from a git-status buffer. Whole-file mutations (`git add`, `git restore`) need no patch; they're issued directly via [`super::run_checked`] by the editor layer. Only hunk-granularity actions go through.

use super::diff::{DiffLineKind, Hunk};
use crate::error::{ErrorType, RiftError};
use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Render `hunk` as a standalone unified-diff patch for `path`, suitable for `git apply`. A hunk never changes a file's path (renames are a whole-file operation elsewhere), so `path` is used verbatim on both sides. `is_new_file` selects the header `git apply --cached` needs to create a brand-new index entry for.
#[must_use]
fn render_patch(path: &str, hunk: &Hunk, is_new_file: bool) -> String {
    render_file_patch(path, hunk, is_new_file.then_some("100644"), None)
}

fn render_file_patch(
    path: &str,
    hunk: &Hunk,
    create: Option<&str>,
    delete: Option<&str>,
) -> String {
    let old = patch_path('a', path);
    let new = patch_path('b', path);
    let mut out = String::new();
    let _ = writeln!(out, "diff --git {old} {new}");
    if let Some(mode) = create {
        let _ = writeln!(out, "new file mode {mode}");
    }
    if let Some(mode) = delete {
        let _ = writeln!(out, "deleted file mode {mode}");
    }
    let _ = writeln!(
        out,
        "--- {}",
        if create.is_some() { "/dev/null" } else { &old }
    );
    let _ = writeln!(
        out,
        "+++ {}",
        if delete.is_some() { "/dev/null" } else { &new }
    );
    let _ = writeln!(
        out,
        "@@ -{},{} +{},{} @@{}",
        hunk.old_start,
        hunk.old_lines,
        hunk.new_start,
        hunk.new_lines,
        if hunk.header.is_empty() {
            String::new()
        } else {
            format!(" {}", hunk.header)
        }
    );
    for line in &hunk.lines {
        let marker = match line.kind {
            DiffLineKind::Context => ' ',
            DiffLineKind::Addition => '+',
            DiffLineKind::Deletion => '-',
        };
        out.push(marker);
        out.push_str(&line.content);
        out.push('\n');
        if line.no_newline {
            out.push_str("\\ No newline at end of file\n");
        }
    }
    out
}

fn patch_path(prefix: char, path: &str) -> String {
    if !path.contains([' ', '\\', '"']) && !path.bytes().any(|byte| byte.is_ascii_control()) {
        return format!("{prefix}/{path}");
    }
    let mut quoted = format!("\"{prefix}/");
    for ch in path.chars() {
        match ch {
            '\\' | '"' => {
                quoted.push('\\');
                quoted.push(ch);
            }
            ch if ch.is_ascii_control() => {
                let _ = write!(quoted, "\\{:03o}", u32::from(ch));
            }
            ch => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(feature = "plugins")]
pub(crate) fn apply_file_hunk(
    repo_root: &Path,
    path: &str,
    hunk: &Hunk,
    create: Option<&str>,
    delete: Option<&str>,
    cached: bool,
) -> Result<(), RiftError> {
    let args: &[_] = if cached {
        &["--cached", "--unidiff-zero"]
    } else {
        &["--unidiff-zero"]
    };
    apply_patch(
        repo_root,
        &render_file_patch(path, hunk, create, delete),
        args,
    )
}

/// Run `git apply <extra_args>` in `repo_root`, piping `patch` over stdin. (`--no-ext-diff` is a `git diff` flag; `git apply` has no such option; it always applies the literal patch text it's given.)
fn apply_patch(repo_root: &Path, patch: &str, extra_args: &[&str]) -> Result<(), RiftError> {
    let mut args = vec!["apply"];
    args.extend_from_slice(extra_args);

    let mut child = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            RiftError::new(
                ErrorType::Execution,
                "GIT_APPLY_SPAWN_FAILED",
                format!("failed to run git apply: {e}"),
            )
        })?;

    child
        .stdin
        .take()
        .expect("stdin was piped")
        .write_all(patch.as_bytes())
        .map_err(|e| {
            RiftError::new(
                ErrorType::Execution,
                "GIT_APPLY_WRITE_FAILED",
                e.to_string(),
            )
        })?;

    let output = child.wait_with_output().map_err(|e| {
        RiftError::new(ErrorType::Execution, "GIT_APPLY_WAIT_FAILED", e.to_string())
    })?;

    if output.status.success() {
        Ok(())
    } else {
        Err(RiftError::new(
            ErrorType::Execution,
            "GIT_APPLY_FAILED",
            format!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ))
    }
}

/// Stages exactly `hunk` with `git apply --cached`. `is_new_file` emits a new-file patch header.
///
/// # Errors
/// Returns `Err` when `git apply --cached` cannot be spawned or rejects the patch.
pub(crate) fn stage_hunk(
    repo_root: &Path,
    path: &str,
    hunk: &Hunk,
    is_new_file: bool,
) -> Result<(), RiftError> {
    apply_patch(
        repo_root,
        &render_patch(path, hunk, is_new_file),
        &["--cached"],
    )
}

/// Unstage exactly `hunk`, leaving the worktree untouched (`git apply --cached -R`).
///
/// # Errors
/// Returns `Err` when `git apply --cached -R` cannot be spawned or rejects the patch.
pub(crate) fn unstage_hunk(repo_root: &Path, path: &str, hunk: &Hunk) -> Result<(), RiftError> {
    apply_patch(
        repo_root,
        &render_patch(path, hunk, false),
        &["--cached", "-R"],
    )
}

/// Reverse-apply `hunk` from the worktree only (`git apply -R`), discarding
/// it from an unstaged diff.
///
/// # Errors
/// Returns `Err` when `git apply -R` cannot be spawned or rejects the patch.
pub(crate) fn discard_hunk_worktree(
    repo_root: &Path,
    path: &str,
    hunk: &Hunk,
) -> Result<(), RiftError> {
    apply_patch(repo_root, &render_patch(path, hunk, false), &["-R"])
}

#[cfg(test)]
#[path = "apply_tests.rs"]
mod apply_tests;
