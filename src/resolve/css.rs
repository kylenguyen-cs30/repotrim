use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::canonical_inside;

fn parse_import_statement(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let start = lower.find("@import")? + "@import".len();
    let mut rest = text[start..].trim_start();
    if rest.to_ascii_lowercase().starts_with("url(") {
        rest = rest[4..].trim_start();
        let quote = rest.chars().next();
        if matches!(quote, Some('"') | Some('\'')) {
            let q = quote.unwrap();
            rest = &rest[1..];
            return rest.find(q).map(|end| rest[..end].trim().to_string());
        }
        if let Some(end) = rest.find(')') {
            return Some(rest[..end].trim().trim_matches(['"', '\'']).to_string());
        }
        return None;
    }
    if let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        rest = &rest[1..];
        return rest.find(quote).map(|end| rest[..end].trim().to_string());
    }
    let end = rest.find(';').unwrap_or(rest.len());
    let value = rest[..end].trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn collect_imports(node: tree_sitter::Node, source: &str, out: &mut Vec<String>) {
    if node.kind() == "import_statement" {
        if let Some(text) = source.get(node.byte_range())
            && let Some(reference) = parse_import_statement(text)
        {
            out.push(reference);
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_imports(child, source, out);
    }
}

fn extract_imports(source: &str) -> Vec<String> {
    let mut parser = tree_sitter::Parser::new();
    if parser
        .set_language(&tree_sitter_css::LANGUAGE.into())
        .is_err()
    {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut refs = Vec::new();
    collect_imports(tree.root_node(), source, &mut refs);
    refs
}

fn is_external_reference(reference: &str) -> bool {
    let lower = reference.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("//")
        || lower.starts_with("data:")
        || reference.starts_with('#')
}

fn resolved_reference(file: &Path, root: &Path, reference: &str) -> Option<PathBuf> {
    if reference.is_empty() || is_external_reference(reference) {
        return None;
    }
    let without_query = reference
        .split(['?', '#'])
        .next()
        .unwrap_or(reference)
        .trim();
    if without_query.is_empty() {
        return None;
    }
    let candidate = if let Some(rest) = without_query.strip_prefix('/') {
        root.join(rest)
    } else {
        file.parent()?.join(without_query)
    };
    canonical_inside(&candidate, root)
}

/// Resolve local CSS `@import` references.
pub fn resolve_imports(file: &Path, repo_root: &Path) -> Vec<PathBuf> {
    let Ok(source) = fs::read_to_string(file) else {
        return Vec::new();
    };
    let root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let mut seen = HashSet::new();
    let mut resolved = Vec::new();
    for reference in extract_imports(&source) {
        if let Some(canonical) = resolved_reference(&file, &root, &reference)
            && canonical != file
            && seen.insert(canonical.clone())
        {
            resolved.push(canonical);
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_import_strings_and_url_forms() {
        let dir = std::env::temp_dir().join(format!("repotrim-css-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("styles/base")).unwrap();
        fs::write(
            dir.join("styles/main.css"),
            "@import \"base/reset.css\";\n@import url('https://example.com/a.css');\n@import url(base/theme.css);\nbody { color: black; }\n",
        )
        .unwrap();
        fs::write(dir.join("styles/base/reset.css"), "body { margin: 0; }\n").unwrap();
        fs::write(dir.join("styles/base/theme.css"), ":root { --x: 1; }\n").unwrap();

        let root = dir.canonicalize().unwrap();
        let resolved = resolve_imports(&root.join("styles/main.css"), &root);
        assert_eq!(
            resolved,
            vec![
                root.join("styles/base/reset.css"),
                root.join("styles/base/theme.css"),
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
