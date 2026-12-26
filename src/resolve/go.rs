use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{canonical_inside, strip_quotes};

fn collect_import_paths(node: tree_sitter::Node, source: &str, out: &mut Vec<String>) {
    if node.kind() == "import_spec"
        && let Some(path) = node.child_by_field_name("path")
        && let Some(text) = source.get(path.byte_range())
    {
        out.push(strip_quotes(text).to_string());
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_import_paths(child, source, out);
    }
}

fn parse(source: &str) -> Vec<String> {
    let mut parser = tree_sitter::Parser::new();
    if parser
        .set_language(&tree_sitter_go::LANGUAGE.into())
        .is_err()
    {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut imports = Vec::new();
    collect_import_paths(tree.root_node(), source, &mut imports);
    imports
}

fn find_module(file: &Path, repo_root: &Path) -> Option<(PathBuf, String)> {
    let mut current = file.parent()?;
    loop {
        if !current.starts_with(repo_root) {
            return None;
        }
        let manifest = current.join("go.mod");
        if let Ok(raw) = fs::read_to_string(&manifest) {
            for line in raw.lines() {
                let line = line.trim();
                if let Some(rest) = line.strip_prefix("module") {
                    let module = rest.split_whitespace().next()?;
                    if !module.is_empty() {
                        return Some((current.to_path_buf(), module.to_string()));
                    }
                }
            }
        }
        if current == repo_root {
            return None;
        }
        current = current.parent()?;
    }
}

/// Resolve Go imports that point at packages inside the same module.
pub fn resolve_imports(file: &Path, repo_root: &Path) -> Vec<PathBuf> {
    let Ok(source) = fs::read_to_string(file) else {
        return Vec::new();
    };
    let root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let Some((module_dir, module_path)) = find_module(&file, &root) else {
        return Vec::new();
    };

    let mut seen = HashSet::new();
    let mut resolved = Vec::new();
    for import in parse(&source) {
        let Some(relative) = import
            .strip_prefix(&module_path)
            .and_then(|rest| rest.strip_prefix('/'))
            .or_else(|| (import == module_path).then_some(""))
        else {
            continue;
        };
        let dir = if relative.is_empty() {
            module_dir.clone()
        } else {
            module_dir.join(relative)
        };
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut package_files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension().and_then(|e| e.to_str()) == Some("go")
                    && !path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.ends_with("_test.go"))
            })
            .collect();
        package_files.sort();
        for candidate in package_files {
            let Some(canonical) = canonical_inside(&candidate, &root) else {
                continue;
            };
            if canonical != file && seen.insert(canonical.clone()) {
                resolved.push(canonical);
            }
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_same_module_imports_to_package_files() {
        let dir = std::env::temp_dir().join(format!("repotrim-go-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("cmd/app")).unwrap();
        fs::create_dir_all(dir.join("internal/store")).unwrap();
        fs::write(dir.join("go.mod"), "module example.com/demo\n\ngo 1.22\n").unwrap();
        fs::write(
            dir.join("cmd/app/main.go"),
            "package main\nimport (\n  \"fmt\"\n  \"example.com/demo/internal/store\"\n)\nfunc main(){ fmt.Println(store.Open()) }\n",
        )
        .unwrap();
        fs::write(
            dir.join("internal/store/db.go"),
            "package store\nfunc Open() int { return 1 }\n",
        )
        .unwrap();
        fs::write(
            dir.join("internal/store/db_test.go"),
            "package store\nfunc TestOpen() {}\n",
        )
        .unwrap();

        let root = dir.canonicalize().unwrap();
        let resolved = resolve_imports(&root.join("cmd/app/main.go"), &root);
        assert_eq!(resolved, vec![root.join("internal/store/db.go")]);

        let _ = fs::remove_dir_all(&dir);
    }
}
