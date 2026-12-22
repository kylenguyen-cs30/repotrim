//! Candidate assembly, focal selection, and deterministic ordering.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use crate::graph::build_graph;
use crate::language::Language;
use crate::prune::render_file;

use super::classify::path_depth;
use super::walk::{FileRole, RawFile};
use super::{RepoTrimOptions, RepotrimError};

const AUTO_FOCAL_LIMIT: usize = 8;
const AUTO_FALLBACK_LIMIT: usize = 4;

#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub rel_path: String,
    pub content: String,
    pub focal: bool,
    pub tier: u8,
    pub subrank: u32,
    pub depth: usize,
    pub is_source: bool,
}

pub(crate) fn assemble_candidates(
    root: &Path,
    options: &RepoTrimOptions,
    raw_files: &[RawFile],
) -> Result<(Vec<Candidate>, Vec<String>), RepotrimError> {
    let mut warnings = Vec::new();

    // Validate explicit focal files and preserve their input order.
    let mut explicit_index: HashMap<String, u32> = HashMap::new();
    let mut explicit_order: Vec<String> = Vec::new();
    for focal in &options.focal_files {
        let candidate_path = if focal.is_absolute() {
            focal.clone()
        } else {
            root.join(focal)
        };
        let canonical = fs::canonicalize(&candidate_path)
            .map_err(|_| RepotrimError::InvalidFocalFile(focal.clone()))?;
        if !canonical.starts_with(root) || !canonical.is_file() {
            return Err(RepotrimError::InvalidFocalFile(focal.clone()));
        }
        let rel = canonical
            .strip_prefix(root)
            .unwrap_or(&canonical)
            .to_string_lossy()
            .replace('\\', "/");
        if !explicit_index.contains_key(&rel) {
            if !raw_files.iter().any(|rf| rf.rel_path == rel) {
                return Err(RepotrimError::InvalidFocalFile(focal.clone()));
            }
            let index = explicit_order.len() as u32;
            explicit_index.insert(rel.clone(), index);
            explicit_order.push(rel);
        }
    }

    let raw_by_rel: HashMap<&str, &RawFile> = raw_files
        .iter()
        .map(|rf| (rf.rel_path.as_str(), rf))
        .collect();
    let raw_by_abs: HashMap<std::path::PathBuf, &RawFile> = raw_files
        .iter()
        .map(|rf| {
            let key = fs::canonicalize(&rf.abs_path).unwrap_or_else(|_| rf.abs_path.clone());
            (key, rf)
        })
        .collect();

    let mut candidates: Vec<Candidate> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // Allowlisted docs/manifests/workflows/Dockerfile always come first.
    for rf in raw_files {
        if let FileRole::Allow(kind) = rf.role
            && seen.insert(rf.rel_path.clone())
        {
            candidates.push(Candidate {
                rel_path: rf.rel_path.clone(),
                content: rf.content.clone(),
                focal: true,
                tier: 0,
                subrank: kind.rank() as u32,
                depth: path_depth(&rf.rel_path),
                is_source: false,
            });
        }
    }

    // Determine graph roots for the deep TS/JS/Python path.
    let supported_sources: Vec<&RawFile> = raw_files
        .iter()
        .filter(|rf| {
            matches!(rf.role, FileRole::Source)
                && Language::detect(Path::new(&rf.rel_path)).is_some()
        })
        .collect();

    let mut graph_roots: Vec<std::path::PathBuf> = Vec::new();
    if !explicit_order.is_empty() {
        for rel in &explicit_order {
            if let Some(rf) = raw_by_rel.get(rel.as_str())
                && Language::detect(Path::new(&rf.rel_path)).is_some()
            {
                let abs = fs::canonicalize(&rf.abs_path).unwrap_or_else(|_| rf.abs_path.clone());
                graph_roots.push(abs);
            }
        }
    } else {
        let mut auto_roots: Vec<&RawFile> = supported_sources
            .iter()
            .copied()
            .filter(|rf| rf.entrypoint && !rf.low_priority)
            .collect();
        auto_roots.sort_by(|a, b| {
            (path_depth(&a.rel_path), a.rel_path.as_str())
                .cmp(&(path_depth(&b.rel_path), b.rel_path.as_str()))
        });
        auto_roots.truncate(AUTO_FOCAL_LIMIT);
        if auto_roots.is_empty() {
            let mut fallback: Vec<&RawFile> = supported_sources
                .iter()
                .copied()
                .filter(|rf| !rf.low_priority)
                .collect();
            fallback.sort_by(|a, b| {
                (path_depth(&a.rel_path), a.rel_path.as_str())
                    .cmp(&(path_depth(&b.rel_path), b.rel_path.as_str()))
            });
            fallback.truncate(AUTO_FALLBACK_LIMIT);
            auto_roots = fallback;
        }
        for rf in auto_roots {
            let abs = fs::canonicalize(&rf.abs_path).unwrap_or_else(|_| rf.abs_path.clone());
            graph_roots.push(abs);
        }
    }

    if !graph_roots.is_empty() {
        match build_graph(&graph_roots) {
            Ok(graph) => {
                for (node_index, node) in graph.files.iter().enumerate() {
                    let abs_key =
                        fs::canonicalize(&node.path).unwrap_or_else(|_| node.path.clone());
                    let Some(rf) = raw_by_abs.get(&abs_key) else {
                        continue;
                    };
                    if seen.contains(&rf.rel_path) {
                        continue;
                    }
                    let content = render_file(&node.path, &rf.content, node.focal);
                    let (tier, subrank) = if let Some(&explicit) = explicit_index.get(&rf.rel_path)
                    {
                        (1, explicit)
                    } else if node.focal {
                        (2, node_index as u32)
                    } else {
                        (3, node_index as u32)
                    };
                    seen.insert(rf.rel_path.clone());
                    candidates.push(Candidate {
                        rel_path: rf.rel_path.clone(),
                        content,
                        focal: node.focal,
                        tier,
                        subrank,
                        depth: path_depth(&rf.rel_path),
                        is_source: true,
                    });
                }
            }
            Err(error) => {
                warnings.push(format!(
                    "repotrim import graph failed; using raw source context: {error:#}"
                ));
            }
        }
    }

    // Remaining source files not handled by the graph/allowlist.
    let explicit_mode = !explicit_order.is_empty();
    for rf in raw_files {
        if seen.contains(&rf.rel_path) {
            continue;
        }
        let (tier, subrank) = if let Some(&explicit) = explicit_index.get(&rf.rel_path) {
            (1, explicit)
        } else if !explicit_mode && rf.entrypoint && !rf.low_priority {
            (2, 0)
        } else if rf.low_priority {
            (5, 0)
        } else {
            (4, 0)
        };
        seen.insert(rf.rel_path.clone());
        candidates.push(Candidate {
            rel_path: rf.rel_path.clone(),
            content: rf.content.clone(),
            focal: true,
            tier,
            subrank,
            depth: path_depth(&rf.rel_path),
            is_source: matches!(rf.role, FileRole::Source),
        });
    }

    candidates.sort_by(|a, b| {
        (a.tier, a.subrank, a.depth, a.rel_path.as_str()).cmp(&(
            b.tier,
            b.subrank,
            b.depth,
            b.rel_path.as_str(),
        ))
    });

    Ok((candidates, warnings))
}
