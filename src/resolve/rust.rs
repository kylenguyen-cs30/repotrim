use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::canonical_inside;

fn collect_mods(node: tree_sitter::Node, source: &str, out: &mut Vec<String>) {
    if node.kind() == "mod_item"
        && node.child_by_field_name("body").is_none()
        && let Some(name) = node.child_by_field_name("name")
        && let Some(text) = source.get(name.byte_range())
    {
        out.push(text.trim().to_string());
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_mods(child, source, out);
    }
}

fn extract_mods(source: &str) -> Vec<String> {
    let mut parser = tree_sitter::Parser::new();
    if parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .is_err()
    {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut mods = Vec::new();
    collect_mods(tree.root_node(), source, &mut mods);
    mods
}

/// Resolve Rust `mod foo;` declarations to local module files.
pub fn resolve_imports(file: &Path, repo_root: &Path) -> Vec<PathBuf> {
    let Ok(source) = fs::read_to_string(file) else {
        return Vec::new();
    };
    let root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let Some(parent) = file.parent() else {
        return Vec::new();
    };
    let file_name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let base = if matches!(file_name, "lib.rs" | "main.rs" | "mod.rs") {
        parent.to_path_buf()
    } else {
        let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        parent.join(stem)
    };

    let mut seen = HashSet::new();
    let mut resolved = Vec::new();
    for module in extract_mods(&source) {
        let candidates = [
            base.join(format!("{module}.rs")),
            base.join(&module).join("mod.rs"),
        ];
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
    fn resolves_mod_declarations_including_nested_modules() {
        let dir = std::env::temp_dir().join(format!("repotrim-rs-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/util")).unwrap();
        fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        fs::write(
            dir.join("src/lib.rs"),
            "mod util;\nmod missing;\npub fn run() {}\n",
        )
        .unwrap();
        fs::write(
            dir.join("src/util/mod.rs"),
            "mod helper;\npub fn util() {}\n",
        )
        .unwrap();
        fs::write(dir.join("src/util/helper.rs"), "pub fn helper() {}\n").unwrap();

        let root = dir.canonicalize().unwrap();
        let resolved = resolve_imports(&root.join("src/lib.rs"), &root);
        assert_eq!(resolved, vec![root.join("src/util/mod.rs")]);

        let nested = resolve_imports(&root.join("src/util/mod.rs"), &root);
        assert_eq!(nested, vec![root.join("src/util/helper.rs")]);

        let _ = fs::remove_dir_all(&dir);
    }
}
