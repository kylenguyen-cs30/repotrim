use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::canonical_inside;

fn collect_declarations(
    node: tree_sitter::Node,
    source: &str,
    imports: &mut Vec<String>,
    package: &mut Option<String>,
) {
    match node.kind() {
        "import_declaration" => {
            if let Some(text) = source.get(node.byte_range()) {
                let mut value = text.trim().trim_start_matches("import").trim();
                value = value.trim_end_matches(';').trim();
                if let Some(rest) = value.strip_prefix("static") {
                    value = rest.trim();
                }
                if !value.is_empty() {
                    imports.push(value.to_string());
                }
            }
        }
        "package_declaration" => {
            if let Some(text) = source.get(node.byte_range()) {
                let value = text
                    .trim()
                    .trim_start_matches("package")
                    .trim()
                    .trim_end_matches(';')
                    .trim();
                if !value.is_empty() {
                    *package = Some(value.to_string());
                }
            }
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_declarations(child, source, imports, package);
    }
}

fn extract(source: &str) -> (Vec<String>, Option<String>) {
    let mut parser = tree_sitter::Parser::new();
    if parser
        .set_language(&tree_sitter_java::LANGUAGE.into())
        .is_err()
    {
        return (Vec::new(), None);
    }
    let Some(tree) = parser.parse(source, None) else {
        return (Vec::new(), None);
    };
    let mut imports = Vec::new();
    let mut package = None;
    collect_declarations(tree.root_node(), source, &mut imports, &mut package);
    (imports, package)
}

fn source_root_for_package(file: &Path, package: &str) -> Option<PathBuf> {
    let mut current = file.parent()?;
    let parts: Vec<&str> = package.split('.').filter(|p| !p.is_empty()).collect();
    for part in parts.iter().rev() {
        if current.file_name().and_then(|n| n.to_str()) != Some(part) {
            return None;
        }
        current = current.parent()?;
    }
    Some(current.to_path_buf())
}

/// Resolve Java imports to local `.java` files under the repository.
pub fn resolve_imports(file: &Path, repo_root: &Path) -> Vec<PathBuf> {
    let Ok(source) = fs::read_to_string(file) else {
        return Vec::new();
    };
    let root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let (imports, package) = extract(&source);

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(package) = package.as_deref()
        && let Some(source_root) = source_root_for_package(&file, package)
    {
        roots.push(source_root);
    }
    for candidate in [
        root.clone(),
        root.join("src/main/java"),
        root.join("src/test/java"),
    ] {
        if candidate.is_dir() && !roots.iter().any(|existing| existing == &candidate) {
            roots.push(candidate);
        }
    }
    roots.retain(|candidate| {
        fs::canonicalize(candidate)
            .map(|canonical| canonical.starts_with(&root))
            .unwrap_or(false)
    });

    let mut seen = HashSet::new();
    let mut resolved = Vec::new();
    for import in imports {
        if import == "*" || import.ends_with(".*") {
            let package_path = import.trim_end_matches(".*").replace('.', "/");
            for source_root in &roots {
                let dir = source_root.join(&package_path);
                let Ok(canonical_dir) = fs::canonicalize(&dir) else {
                    continue;
                };
                if !canonical_dir.starts_with(&root) {
                    continue;
                }
                let Ok(entries) = fs::read_dir(&canonical_dir) else {
                    continue;
                };
                let mut files: Vec<PathBuf> = entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("java"))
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
                    break;
                }
            }
            continue;
        }
        if import.contains('*') {
            continue;
        }
        let mut relative = PathBuf::new();
        for part in import.split('.') {
            relative.push(part);
        }
        relative.set_extension("java");
        for source_root in &roots {
            let candidate = source_root.join(&relative);
            if let Some(canonical) = canonical_inside(&candidate, &root)
                && canonical != file
                && seen.insert(canonical.clone())
            {
                resolved.push(canonical);
                break;
            }
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_explicit_and_wildcard_imports() {
        let dir = std::env::temp_dir().join(format!("repotrim-java-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/main/java/com/demo/util")).unwrap();
        fs::create_dir_all(dir.join("src/main/java/com/demo/model")).unwrap();
        fs::write(dir.join("pom.xml"), "<project/>").unwrap();
        fs::write(
            dir.join("src/main/java/com/demo/App.java"),
            "package com.demo;\nimport com.demo.util.Helper;\nimport com.demo.model.*;\nimport java.util.List;\npublic class App {}\n",
        )
        .unwrap();
        fs::write(
            dir.join("src/main/java/com/demo/util/Helper.java"),
            "package com.demo.util;\npublic class Helper {}\n",
        )
        .unwrap();
        fs::write(
            dir.join("src/main/java/com/demo/model/User.java"),
            "package com.demo.model;\npublic class User {}\n",
        )
        .unwrap();

        let root = dir.canonicalize().unwrap();
        let resolved = resolve_imports(&root.join("src/main/java/com/demo/App.java"), &root);
        assert_eq!(
            resolved,
            vec![
                root.join("src/main/java/com/demo/util/Helper.java"),
                root.join("src/main/java/com/demo/model/User.java"),
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
