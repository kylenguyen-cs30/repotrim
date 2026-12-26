//! Whole-repository trimming for arbitrary local checkouts.
//!
//! Repo mode walks a repository directory deterministically, selects focal
//! source files plus allowlisted project files (README, manifests, workflows,
//! Dockerfile), keeps deep import-graph pruning for TS/JS and Python, and uses
//! a generic raw-context path for all other languages. Output is packed into a
//! hard token budget and rendered as Markdown or a JSON token ledger.

mod budget;
mod classify;
mod select;
pub(crate) mod walk;

use std::path::{Path, PathBuf};

use crate::output::{OutputFile, render_ledger, render_markdown};

/// Default total token budget for repo mode.
pub const DEFAULT_TOKEN_BUDGET: usize = 25_000;
/// Default maximum number of files visited while walking a repository.
pub const DEFAULT_MAX_VISITED_FILES: usize = 5_000;
/// Default maximum size in bytes for a single file considered by repo mode.
pub const DEFAULT_MAX_FILE_BYTES: usize = 1_048_576;
/// Marker appended when a source file is truncated to fit the remaining budget.
pub const TRUNCATION_MARKER: &str = "\n… [truncated by repotrim budget]\n";

/// Options controlling whole-repository trimming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoTrimOptions {
    /// Hard upper bound for total token count in the result.
    pub token_budget: usize,
    /// Optional explicit focal files (relative to repo root, or absolute paths
    /// inside the repo). Overrides automatic focal-file selection.
    pub focal_files: Vec<PathBuf>,
    /// Maximum number of files to visit while walking the repository.
    pub max_visited_files: usize,
    /// Maximum size in bytes for an individual file.
    pub max_file_bytes: usize,
}

impl Default for RepoTrimOptions {
    fn default() -> Self {
        Self {
            token_budget: DEFAULT_TOKEN_BUDGET,
            focal_files: Vec::new(),
            max_visited_files: DEFAULT_MAX_VISITED_FILES,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
        }
    }
}

/// Why a file was omitted from the result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Ignored by rule (for example a lockfile).
    Ignored,
    /// Detected as binary content.
    Binary,
    /// Not valid UTF-8 text.
    NotUtf8,
    /// Larger than `RepoTrimOptions::max_file_bytes`.
    TooLarge,
    /// Did not fit in the remaining token budget.
    BudgetExceeded,
    /// The visited-file cap was reached before visiting this file.
    VisitedCap,
}

/// One file recorded as skipped during repo trimming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedFile {
    pub path: String,
    pub reason: SkipReason,
}

/// Result of [`trim_repository`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrimmedRepo {
    pub files: Vec<OutputFile>,
    pub total_tokens: usize,
    pub skipped: Vec<SkippedFile>,
    pub warnings: Vec<String>,
}

impl TrimmedRepo {
    /// Render the selected files as the standard repotrim Markdown bundle.
    pub fn to_markdown(&self) -> String {
        render_markdown(&self.files)
    }

    /// Render the selected files as the JSON token ledger.
    pub fn to_ledger_json(&self) -> String {
        render_ledger(&self.files)
    }
}

/// Token savings statistics for a repo-mode trim.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TrimStats {
    pub original_tokens: usize,
    pub selected_tokens: usize,
    pub saved_tokens: usize,
    pub saved_percent: f64,
    pub files_selected: usize,
    pub files_skipped: usize,
}

impl TrimStats {
    /// Human-readable one-line summary for CLI output.
    pub fn summary_line(&self) -> String {
        format!(
            "{} -> {} tokens ({:.1}% saved) · {} files included · {} skipped",
            self.original_tokens,
            self.selected_tokens,
            self.saved_percent,
            self.files_selected,
            self.files_skipped
        )
    }
}

/// Errors returned by [`trim_repository`].
#[derive(Debug, thiserror::Error)]
pub enum RepotrimError {
    #[error("repository root is not a readable directory: {0}")]
    InvalidRoot(PathBuf),
    #[error("focal file is not a readable file inside the repository: {0}")]
    InvalidFocalFile(PathBuf),
    #[error("cannot read repository entry {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Trim a local repository directory into a deterministic, token-budgeted
/// context bundle for LLM consumption.
pub fn trim_repository(
    repo_root: &Path,
    options: &RepoTrimOptions,
) -> Result<TrimmedRepo, RepotrimError> {
    trim_repository_inner(repo_root, options).map(|(trimmed, _)| trimmed)
}

/// Like [`trim_repository`], also returning token savings statistics comparing
/// the whole walked repository with the selected bundle.
pub fn trim_repository_with_stats(
    repo_root: &Path,
    options: &RepoTrimOptions,
) -> Result<(TrimmedRepo, TrimStats), RepotrimError> {
    trim_repository_inner(repo_root, options)
}

fn trim_repository_inner(
    repo_root: &Path,
    options: &RepoTrimOptions,
) -> Result<(TrimmedRepo, TrimStats), RepotrimError> {
    let root_meta = std::fs::metadata(repo_root)
        .map_err(|_| RepotrimError::InvalidRoot(repo_root.to_path_buf()))?;
    if !root_meta.is_dir() {
        return Err(RepotrimError::InvalidRoot(repo_root.to_path_buf()));
    }
    let root = std::fs::canonicalize(repo_root)
        .map_err(|_| RepotrimError::InvalidRoot(repo_root.to_path_buf()))?;
    if !root.is_dir() {
        return Err(RepotrimError::InvalidRoot(repo_root.to_path_buf()));
    }

    let walked = walk::walk_repository(&root, options)?;
    let original_tokens = walked
        .files
        .iter()
        .map(|file| crate::tokens::count(&file.content))
        .sum::<usize>();
    let (candidates, select_warnings) = select::assemble_candidates(&root, options, &walked.files)?;
    let mut skipped = walked.skipped;
    let mut warnings = walked.warnings;
    warnings.extend(select_warnings);
    let (files, total_tokens) = budget::pack(
        candidates,
        options.token_budget,
        &mut skipped,
        &mut warnings,
    );
    let saved_tokens = original_tokens.saturating_sub(total_tokens);
    let saved_percent = if original_tokens == 0 {
        0.0
    } else {
        (saved_tokens as f64 / original_tokens as f64) * 100.0
    };
    let stats = TrimStats {
        original_tokens,
        selected_tokens: total_tokens,
        saved_tokens,
        saved_percent,
        files_selected: files.len(),
        files_skipped: skipped.len(),
    };

    Ok((
        TrimmedRepo {
            files,
            total_tokens,
            skipped,
            warnings,
        },
        stats,
    ))
}
