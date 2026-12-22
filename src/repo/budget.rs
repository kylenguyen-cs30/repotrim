//! Deterministic greedy token-budget packing with truncation fallback.

use std::path::Path;

use crate::output::{OutputFile, fence_language};
use crate::tokens::count;

use super::select::Candidate;
use super::{SkipReason, SkippedFile, TRUNCATION_MARKER};

pub(crate) fn pack(
    candidates: Vec<Candidate>,
    token_budget: usize,
    skipped: &mut Vec<SkippedFile>,
    warnings: &mut Vec<String>,
) -> (Vec<OutputFile>, usize) {
    let mut files: Vec<OutputFile> = Vec::new();
    let mut total_tokens = 0usize;
    let mut any_source = false;

    for candidate in candidates {
        let tokens = count(&candidate.content);
        if total_tokens.saturating_add(tokens) <= token_budget {
            total_tokens += tokens;
            if candidate.is_source {
                any_source = true;
            }
            files.push(OutputFile {
                path: candidate.rel_path.clone(),
                language: fence_language(Path::new(&candidate.rel_path)),
                content: candidate.content,
                focal: candidate.focal,
                tokens,
            });
            continue;
        }

        if !any_source && candidate.is_source && token_budget > total_tokens {
            let remaining = token_budget - total_tokens;
            if let Some((content, truncated_tokens)) =
                truncate_to_budget(&candidate.content, remaining, TRUNCATION_MARKER)
            {
                total_tokens += truncated_tokens;
                warnings.push(format!(
                    "truncated {} to fit remaining token budget",
                    candidate.rel_path
                ));
                files.push(OutputFile {
                    path: candidate.rel_path.clone(),
                    language: fence_language(Path::new(&candidate.rel_path)),
                    content,
                    focal: true,
                    tokens: truncated_tokens,
                });
                any_source = true;
                continue;
            }
        }

        skipped.push(SkippedFile {
            path: candidate.rel_path,
            reason: SkipReason::BudgetExceeded,
        });
    }

    (files, total_tokens)
}

fn render_prefix(content: &str, end: usize, marker: &str) -> (String, usize) {
    let mut out = String::with_capacity(end + marker.len());
    out.push_str(&content[..end]);
    out.push_str(marker);
    let tokens = count(&out);
    (out, tokens)
}

fn truncate_to_budget(content: &str, remaining: usize, marker: &str) -> Option<(String, usize)> {
    if remaining == 0 {
        return None;
    }
    let marker_tokens = count(marker);
    if marker_tokens > remaining {
        return None;
    }

    let mut boundaries: Vec<usize> = content.char_indices().map(|(i, _)| i).collect();
    boundaries.push(content.len());

    let mut lo = 0usize;
    let mut hi = boundaries.len().saturating_sub(1);
    let mut best = 0usize;
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let end = boundaries[mid];
        let (_, tokens) = render_prefix(content, end, marker);
        if tokens <= remaining {
            best = mid;
            if mid == boundaries.len().saturating_sub(1) {
                break;
            }
            lo = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }

    // BPE token counts are not guaranteed strictly monotonic for every prefix;
    // adjust to the closest valid boundary that fits.
    while best > 0 {
        let end = boundaries[best];
        let (_, tokens) = render_prefix(content, end, marker);
        if tokens <= remaining {
            break;
        }
        best -= 1;
    }
    while best + 1 < boundaries.len() {
        let end = boundaries[best + 1];
        let (_, tokens) = render_prefix(content, end, marker);
        if tokens <= remaining {
            best += 1;
        } else {
            break;
        }
    }

    let end = boundaries[best];
    if end == 0 {
        return None;
    }
    let (rendered, tokens) = render_prefix(content, end, marker);
    if tokens > remaining {
        return None;
    }
    Some((rendered, tokens))
}
