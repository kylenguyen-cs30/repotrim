use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::canonical_inside;

fn collect_usings(node: tree_sitter::Node, source: &str, out: &mut Vec<String>) {
    if node.kind() == "using_directive"
        && let Some(text) = source.get(node.byte_range())
    {
        let mut value = text
            .trim()
            .trim_start_matches("global")
            .trim_start_matches("using")
            .trim();
        value = value.trim_end_matches(';').trim();
        if value.contains('=') {
            return;
        }
        if let Some(rest) = value.strip_prefix("static") {
            value = rest.trim();
        }
        if !value.is_empty() {
            out.push(value.to_string());
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_usings(child, source, out);
    }
}

fn extract_usings(source: &str) -> Vec<String> {
    let mut parser = tree_sitter::Parser::new();
    if parser
        .set_language(&tree_sitter_c_sharp::LANGUAGE.into())
        .is_err()
    {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut usings = Vec::new();
    collect_usings(tree.root_node(), source, &mut usings);
    usings
}

/// Resolve C# `using Namespace;` directives to local `.cs` files whose folder
/// path matches the namespace under the repository or a source root.
pub fn resolve_imports(file: &Path, repo_root: &Path) -> Vec<PathBuf> {
    let Ok(source) = fs::read_to_string(file) else {
        return Vec::new();
    };
    let root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());

    let mut roots: Vec<PathBuf> = Vec::new();
    let mut current = file.parent();
    while let Some(dir) = current {
        if dir.starts_with(&root) && !roots.iter().any(|existing| existing == dir) {
            roots.push(dir.to_path_buf());
        }
        if dir == root {
            break;
        }
        current = dir.parent();
    }
    for candidate in [root.clone(), root.join("src")] {
        if candidate.is_dir() && !roots.iter().any(|existing| existing == &candidate) {
            roots.push(candidate);
        }
    }

    let mut seen = HashSet::new();
    let mut resolved = Vec::new();
    for using in extract_usings(&source) {
        let parts: Vec<&str> = using.split('.').filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            continue;
        }
        'search: for source_root in &roots {
            // Namespaces often mirror folders, but a project's root namespace
            // prefix may not be part of its folder layout (for example
            // `src/App/Models/User.cs` with namespace `App.Models`). Try the
            // full namespace path first, then shorter suffixes.
            for start in 0..parts.len() {
                let relative: PathBuf = parts[start..].iter().collect();
                let dir = source_root.join(&relative);
                let Ok(canonical_dir) = fs::canonicalize(&dir) else {
                    continue;
                };
                if !canonical_dir.starts_with(&root) || !canonical_dir.is_dir() {
                    continue;
                }
                let Ok(entries) = fs::read_dir(&canonical_dir) else {
                    continue;
                };
                let mut files: Vec<PathBuf> = entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("cs"))
                    .collect();
                files.sort();
                let mut added = false;
                for candidate in files {
                    if let Some(canonical) = canonical_inside(&candidate, &root)
                        && canonical != file
                        && seen.insert(canonical.clone())
                    {
                        resolved.push(canonical);
                        added = true;
                    }
                }
                if added {
                    break 'search;
                }
            }
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_namespace_usings_to_local_files() {
        let dir = std::env::temp_dir().join(format!("repotrim-cs-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/App/Services")).unwrap();
        fs::create_dir_all(dir.join("src/App/Models")).unwrap();
        fs::write(dir.join("src/App/App.csproj"), "<Project/>").unwrap();
        fs::write(
            dir.join("src/App/Services/UserService.cs"),
            "using System;\nusing App.Models;\nnamespace App.Services;\npublic class UserService {}\n",
        )
        .unwrap();
        fs::write(
            dir.join("src/App/Models/User.cs"),
            "namespace App.Models;\npublic class User {}\n",
        )
        .unwrap();

        let root = dir.canonicalize().unwrap();
        let resolved = resolve_imports(&root.join("src/App/Services/UserService.cs"), &root);
        assert_eq!(resolved, vec![root.join("src/App/Models/User.cs")]);

        let _ = fs::remove_dir_all(&dir);
    }
}
