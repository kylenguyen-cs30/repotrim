//! Deterministic, `.gitignore`-aware repository walking for repo mode.

use std::fs;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;

use super::classify::{
    self, AllowKind, is_hard_skipped_dir, is_lockfile, is_source_like, looks_binary,
};
use super::{RepoTrimOptions, RepotrimError, SkipReason, SkippedFile};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileRole {
    Allow(AllowKind),
    Source,
}

#[derive(Debug, Clone)]
pub(crate) struct RawFile {
    pub abs_path: PathBuf,
    pub rel_path: String,
    pub content: String,
    pub role: FileRole,
    pub entrypoint: bool,
    pub low_priority: bool,
}

#[derive(Debug, Default)]
pub(crate) struct WalkOutput {
    pub files: Vec<RawFile>,
    pub skipped: Vec<SkippedFile>,
    pub warnings: Vec<String>,
}

pub(crate) fn walk_repository(
    root: &Path,
    options: &RepoTrimOptions,
) -> Result<WalkOutput, RepotrimError> {
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(false)
        .parents(false)
        .require_git(false)
        .follow_links(false);
    builder.filter_entry(|entry| {
        if entry.depth() == 0 {
            return true;
        }
        match entry.file_type() {
            Some(ft) if ft.is_dir() => {
                let name = entry.file_name().to_string_lossy();
                !is_hard_skipped_dir(&name)
            }
            _ => true,
        }
    });

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    let mut walk_warnings: Vec<String> = Vec::new();
    for result in builder.build() {
        match result {
            Ok(entry) => {
                if entry.depth() == 0 {
                    continue;
                }
                let Some(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_file() {
                    continue;
                }
                let rel = entry
                    .path()
                    .strip_prefix(root)
                    .unwrap_or_else(|_| entry.path())
                    .to_string_lossy()
                    .replace('\\', "/");
                if rel.is_empty() {
                    continue;
                }
                entries.push((rel, entry.path().to_path_buf()));
            }
            Err(error) => walk_warnings.push(format!("walk error: {error}")),
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut output = WalkOutput {
        files: Vec::new(),
        skipped: Vec::new(),
        warnings: walk_warnings,
    };
    for (visited, (rel_path, abs_path)) in entries.into_iter().enumerate() {
        if visited >= options.max_visited_files {
            output.skipped.push(SkippedFile {
                path: rel_path,
                reason: SkipReason::VisitedCap,
            });
            output.warnings.push(format!(
                "visited file cap ({}) reached; remaining files were not visited",
                options.max_visited_files
            ));
            break;
        }

        let lower_name = abs_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if is_lockfile(&lower_name) {
            output.skipped.push(SkippedFile {
                path: rel_path,
                reason: SkipReason::Ignored,
            });
            continue;
        }

        let classify_role = if let Some(kind) = classify::allowlisted_kind(&rel_path) {
            Some(FileRole::Allow(kind))
        } else if is_source_like(&rel_path) {
            Some(FileRole::Source)
        } else {
            None
        };
        let Some(role) = classify_role else {
            continue;
        };

        let metadata = match fs::metadata(&abs_path) {
            Ok(meta) => meta,
            Err(error) => {
                output
                    .warnings
                    .push(format!("cannot stat {rel_path}: {error}"));
                continue;
            }
        };
        if metadata.len() > options.max_file_bytes as u64 {
            output.skipped.push(SkippedFile {
                path: rel_path,
                reason: SkipReason::TooLarge,
            });
            continue;
        }

        let bytes = match fs::read(&abs_path) {
            Ok(bytes) => bytes,
            Err(error) => {
                output
                    .warnings
                    .push(format!("cannot read {rel_path}: {error}"));
                output.skipped.push(SkippedFile {
                    path: rel_path,
                    reason: SkipReason::Ignored,
                });
                continue;
            }
        };
        if looks_binary(&bytes) {
            output.skipped.push(SkippedFile {
                path: rel_path,
                reason: SkipReason::Binary,
            });
            continue;
        }
        let content = match String::from_utf8(bytes) {
            Ok(content) => content,
            Err(_) => {
                output.skipped.push(SkippedFile {
                    path: rel_path,
                    reason: SkipReason::NotUtf8,
                });
                continue;
            }
        };

        let entrypoint = classify::is_entrypoint(&rel_path);
        let low_priority = classify::is_low_priority(&rel_path);
        output.files.push(RawFile {
            abs_path,
            rel_path,
            content,
            role,
            entrypoint,
            low_priority,
        });
    }

    Ok(output)
}
