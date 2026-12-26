use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{canonical_inside, strip_quotes};

fn is_external_reference(reference: &str) -> bool {
    let lower = reference.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("//")
        || lower.starts_with("data:")
        || lower.starts_with("mailto:")
        || lower.starts_with("javascript:")
        || lower.starts_with('#')
}

fn node_text<'a>(node: tree_sitter::Node, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or("")
}

fn tag_attribute(tag: tree_sitter::Node, source: &str, wanted: &str) -> Option<String> {
    let mut cursor = tag.walk();
    for child in tag.named_children(&mut cursor) {
        if child.kind() != "attribute" {
            continue;
        }
        let mut attr_cursor = child.walk();
        let mut name: Option<String> = None;
        let mut value: Option<String> = None;
        for part in child.named_children(&mut attr_cursor) {
            match part.kind() {
                "attribute_name" => name = Some(node_text(part, source).trim().to_string()),
                "attribute_value" | "quoted_attribute_value" => {
                    value = Some(strip_quotes(node_text(part, source)).to_string())
                }
                _ => {}
            }
        }
        if name.is_some_and(|n| n.eq_ignore_ascii_case(wanted)) {
            return value;
        }
    }
    None
}

fn collect_references(node: tree_sitter::Node, source: &str, out: &mut Vec<String>) {
    if matches!(node.kind(), "start_tag" | "self_closing_tag") {
        let mut cursor = node.walk();
        let tag_name = node
            .named_children(&mut cursor)
            .find(|child| child.kind() == "tag_name")
            .map(|child| node_text(child, source).trim().to_ascii_lowercase())
            .unwrap_or_default();
        if tag_name == "script" {
            if let Some(src) = tag_attribute(node, source, "src") {
                out.push(src.trim().to_string());
            }
        } else if tag_name == "link" {
            let rel = tag_attribute(node, source, "rel")
                .map(|value| value.to_ascii_lowercase())
                .unwrap_or_default();
            if rel.split_whitespace().any(|part| part == "stylesheet")
                && let Some(href) = tag_attribute(node, source, "href")
            {
                out.push(href.trim().to_string());
            }
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_references(child, source, out);
    }
}

fn extract_references(source: &str) -> Vec<String> {
    let mut parser = tree_sitter::Parser::new();
    if parser
        .set_language(&tree_sitter_html::LANGUAGE.into())
        .is_err()
    {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut refs = Vec::new();
    collect_references(tree.root_node(), source, &mut refs);
    refs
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

/// Resolve local `<script src>` and `<link rel="stylesheet" href>` references.
pub fn resolve_imports(file: &Path, repo_root: &Path) -> Vec<PathBuf> {
    let Ok(source) = fs::read_to_string(file) else {
        return Vec::new();
    };
    let root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let mut seen = HashSet::new();
    let mut resolved = Vec::new();
    for reference in extract_references(&source) {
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
    fn resolves_script_and_stylesheet_references() {
        let dir = std::env::temp_dir().join(format!("repotrim-html-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::write(
            dir.join("index.html"),
            "<html><head><link rel=\"stylesheet\" href=\"assets/site.css\"></head><body><script src=\"assets/app.js\"></script><script>inline()</script></body></html>\n",
        )
        .unwrap();
        fs::write(dir.join("assets/site.css"), "body { color: black; }\n").unwrap();
        fs::write(dir.join("assets/app.js"), "console.log(1);\n").unwrap();

        let root = dir.canonicalize().unwrap();
        let resolved = resolve_imports(&root.join("index.html"), &root);
        assert_eq!(
            resolved,
            vec![root.join("assets/site.css"), root.join("assets/app.js"),]
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
