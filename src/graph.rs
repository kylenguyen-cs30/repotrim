use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::language::Language;
use crate::resolve::{c, csharp, css, go, html, java, python, rust, typescript};
use crate::root::{TsConfig, find_repo_root};

/// One reachable local source file in the dependency graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileNode {
    /// Canonical path of the file.
    pub path: PathBuf,
    /// True when the file was passed as a focal root (kept in full);
    /// false when it is a reachable dependency (to be pruned).
    pub focal: bool,
    /// Canonical local dependencies in deterministic import order.
    pub dependencies: Vec<PathBuf>,
}

/// The deduped, cycle-safe transitive closure of local files reachable from
/// the focal roots. Files are ordered deterministically: focal files in input
/// order, then BFS discovery order.
#[derive(Debug, Clone)]
pub struct Graph {
    /// Repo root of the first supported focal file.
    pub root: PathBuf,
    pub files: Vec<FileNode>,
}

/// Build the local import graph starting from `roots`.
///
/// Unsupported focal extensions are skipped. Local files are deduped by
/// canonical path, and a visited set ensures import cycles terminate.
pub fn build_graph(roots: &[PathBuf]) -> Result<Graph> {
    let mut index: HashMap<PathBuf, usize> = HashMap::new();
    let mut files: Vec<FileNode> = Vec::new();
    let mut queue: VecDeque<usize> = VecDeque::new();
    let mut graph_root: Option<PathBuf> = None;

    // Seed the queue with focal files in input order; dedupe duplicates while
    // keeping the focal flag.
    for root in roots {
        let canonical =
            fs::canonicalize(root).with_context(|| format!("cannot resolve {}", root.display()))?;
        if Language::detect(&canonical).is_none() {
            continue;
        }
        if let Some(&existing) = index.get(&canonical) {
            files[existing].focal = true;
            continue;
        }
        if graph_root.is_none() {
            graph_root = Some(repo_root_for(&canonical));
        }
        let idx = files.len();
        index.insert(canonical.clone(), idx);
        files.push(FileNode {
            path: canonical,
            focal: true,
            dependencies: Vec::new(),
        });
        queue.push_back(idx);
    }

    let mut tsconfigs: HashMap<PathBuf, TsConfig> = HashMap::new();

    while let Some(idx) = queue.pop_front() {
        let path = files[idx].path.clone();
        let Some(language) = Language::detect(&path) else {
            continue;
        };
        let repo_root = repo_root_for(&path);
        let dependencies = match language {
            Language::TypeScript => {
                let config = tsconfigs
                    .entry(repo_root.clone())
                    .or_insert_with(|| TsConfig::load(&repo_root));
                typescript::resolve_imports(&path, &repo_root, config)
            }
            Language::Python => python::resolve_imports(&path, &repo_root),
            Language::Go => go::resolve_imports(&path, &repo_root),
            Language::Rust => rust::resolve_imports(&path, &repo_root),
            Language::C => c::resolve_imports(&path, &repo_root, false),
            Language::Cpp => c::resolve_imports(&path, &repo_root, true),
            Language::Java => java::resolve_imports(&path, &repo_root),
            Language::CSharp => csharp::resolve_imports(&path, &repo_root),
            Language::Html => html::resolve_imports(&path, &repo_root),
            Language::Css => css::resolve_imports(&path, &repo_root),
        };

        files[idx].dependencies = dependencies.clone();

        for dep in dependencies {
            if index.contains_key(&dep) {
                continue;
            }
            let idx = files.len();
            index.insert(dep.clone(), idx);
            files.push(FileNode {
                path: dep,
                focal: false,
                dependencies: Vec::new(),
            });
            queue.push_back(idx);
        }
    }

    let fallback_root = roots
        .first()
        .and_then(|p| fs::canonicalize(p).ok())
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default();

    Ok(Graph {
        root: graph_root.unwrap_or(fallback_root),
        files,
    })
}

fn repo_root_for(file: &Path) -> PathBuf {
    find_repo_root(file).unwrap_or_else(|| {
        file.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| file.to_path_buf())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedupes_cycles_and_orders_focals_before_bfs_dependencies() {
        let dir = std::env::temp_dir().join(format!("repotrim-graph-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("package.json"), "{}").unwrap();
        fs::write(dir.join("tsconfig.json"), "{}").unwrap();
        fs::write(
            dir.join("src/a.ts"),
            "import './b';\nimport { c } from './c';\n",
        )
        .unwrap();
        fs::write(
            dir.join("src/b.ts"),
            "import './c';\nimport './a';\n", // cycle a -> b -> a and b -> c
        )
        .unwrap();
        fs::write(dir.join("src/c.ts"), "import './b';\n").unwrap();

        let root = dir.canonicalize().unwrap();
        let graph = build_graph(&[root.join("src/a.ts")]).unwrap();
        let paths: Vec<PathBuf> = graph.files.iter().map(|f| f.path.clone()).collect();
        assert_eq!(
            paths,
            vec![
                root.join("src/a.ts"),
                root.join("src/b.ts"),
                root.join("src/c.ts"),
            ]
        );
        assert!(graph.files[0].focal);
        assert!(!graph.files[1].focal);
        assert!(!graph.files[2].focal);
        assert_eq!(
            graph.files[0].dependencies,
            vec![root.join("src/b.ts"), root.join("src/c.ts")]
        );
        assert_eq!(
            graph.files[1].dependencies,
            vec![root.join("src/c.ts"), root.join("src/a.ts")]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn marks_every_focal_file_full_even_if_reachable_as_dependency() {
        let dir =
            std::env::temp_dir().join(format!("repotrim-graph-focal-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("package.json"), "{}").unwrap();
        fs::write(dir.join("a.ts"), "import './b';\n").unwrap();
        fs::write(dir.join("b.ts"), "export const b = 1;\n").unwrap();

        let root = dir.canonicalize().unwrap();
        let graph = build_graph(&[root.join("a.ts"), root.join("b.ts")]).unwrap();
        assert_eq!(graph.files.len(), 2);
        assert!(graph.files.iter().all(|f| f.focal));
        assert_eq!(graph.files[0].path, root.join("a.ts"));
        assert_eq!(graph.files[1].path, root.join("b.ts"));

        let _ = fs::remove_dir_all(&dir);
    }
}
