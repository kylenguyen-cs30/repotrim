use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::canonical_inside;

fn collect_includes(node: tree_sitter::Node, source: &str, out: &mut Vec<String>) {
    if node.kind() == "preproc_include"
        && let Some(path) = node.child_by_field_name("path")
        && let Some(text) = source.get(path.byte_range())
    {
        let trimmed = text.trim();
        if trimmed.starts_with('"') {
            out.push(trimmed.trim_matches('"').to_string());
        } else if trimmed.starts_with('<') && trimmed.ends_with('>') {
            out.push(trimmed[1..trimmed.len() - 1].to_string());
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_includes(child, source, out);
    }
}

fn extract_includes(source: &str, cpp: bool) -> Vec<String> {
    let mut parser = tree_sitter::Parser::new();
    let language: tree_sitter::Language = if cpp {
        tree_sitter_cpp::LANGUAGE.into()
    } else {
        tree_sitter_c::LANGUAGE.into()
    };
    if parser.set_language(&language).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut includes = Vec::new();
    collect_includes(tree.root_node(), source, &mut includes);
    includes
}

/// Resolve local `#include` directives relative to the file and repo root.
pub fn resolve_imports(file: &Path, repo_root: &Path, cpp: bool) -> Vec<PathBuf> {
    let Ok(source) = fs::read_to_string(file) else {
        return Vec::new();
    };
    let root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let Some(parent) = file.parent() else {
        return Vec::new();
    };

    let mut seen = HashSet::new();
    let mut resolved = Vec::new();
    for include in extract_includes(&source, cpp) {
        if include.starts_with('/') {
            continue;
        }
        let mut candidates: Vec<PathBuf> = Vec::new();
        let mut current = Some(parent);
        while let Some(dir) = current {
            candidates.push(dir.join(&include));
            candidates.push(dir.join("include").join(&include));
            if dir == root {
                break;
            }
            current = dir.parent();
        }
        candidates.push(root.join("include").join(&include));
        candidates.push(root.join(&include));

        for candidate in candidates {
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
    fn resolves_quoted_and_angle_local_includes() {
        let dir = std::env::temp_dir().join(format!("repotrim-c-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("include")).unwrap();
        fs::write(dir.join("CMakeLists.txt"), "project(demo)\n").unwrap();
        fs::write(dir.join("src/util.h"), "#pragma once\nint util(void);\n").unwrap();
        fs::write(
            dir.join("include/config.h"),
            "#pragma once\n#define PORT 8080\n",
        )
        .unwrap();
        fs::write(
            dir.join("src/main.c"),
            "#include \"util.h\"\n#include <config.h>\n#include <stdio.h>\nint main(void) { return util(); }\n",
        )
        .unwrap();

        let root = dir.canonicalize().unwrap();
        let resolved = resolve_imports(&root.join("src/main.c"), &root, false);
        assert_eq!(
            resolved,
            vec![root.join("src/util.h"), root.join("include/config.h")]
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
