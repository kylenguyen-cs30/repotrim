//! AST-based identifier extraction and import-alias tracking for reference search.

use std::collections::HashMap;
use std::path::Path;

use tree_sitter::{Node, Parser};

use crate::language::Language;

#[derive(Debug, Clone)]
pub(crate) struct Occurrence {
    pub token: String,
    pub line: usize,
    pub snippet: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct FileRefs {
    pub occurrences: Vec<Occurrence>,
    pub aliases: HashMap<String, Vec<String>>,
}

pub(crate) fn language_grammar(language: Language) -> Option<tree_sitter::Language> {
    match language {
        Language::TypeScript => Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        Language::Python => Some(tree_sitter_python::LANGUAGE.into()),
        Language::Go => Some(tree_sitter_go::LANGUAGE.into()),
        Language::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
        Language::C => Some(tree_sitter_c::LANGUAGE.into()),
        Language::Cpp => Some(tree_sitter_cpp::LANGUAGE.into()),
        Language::Java => Some(tree_sitter_java::LANGUAGE.into()),
        Language::CSharp => Some(tree_sitter_c_sharp::LANGUAGE.into()),
        Language::Css => Some(tree_sitter_css::LANGUAGE.into()),
        Language::Html => Some(tree_sitter_html::LANGUAGE.into()),
    }
}

pub(crate) fn extract_file_refs(path: &Path, source: &str) -> Option<FileRefs> {
    let language = Language::detect(path)?;
    if matches!(language, Language::Html | Language::Css) {
        return None;
    }
    let grammar = if matches!(language, Language::TypeScript)
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "tsx" | "jsx" | "js" | "mjs" | "cjs"
                )
            }) {
        tree_sitter_typescript::LANGUAGE_TSX.into()
    } else {
        language_grammar(language)?
    };
    let mut parser = Parser::new();
    parser.set_language(&grammar).ok()?;
    let tree = parser.parse(source, None)?;
    let mut refs = FileRefs::default();
    visit(tree.root_node(), source, &mut refs);
    Some(refs)
}

fn visit(node: Node, source: &str, refs: &mut FileRefs) {
    let kind = node.kind();
    if kind == "comment"
        || kind.ends_with("_comment")
        || kind.contains("string_content")
        || kind.contains("string_fragment")
        || kind.contains("escape_sequence")
        || kind == "raw_text"
    {
        return;
    }
    collect_alias(node, source, refs);
    if kind.ends_with("identifier") {
        let text = source.get(node.byte_range()).unwrap_or("").trim();
        if is_identifier_token(text) {
            let line = line_of(node, source);
            let snippet = source
                .lines()
                .nth(line.saturating_sub(1))
                .unwrap_or("")
                .trim();
            refs.occurrences.push(Occurrence {
                token: text.to_string(),
                line,
                snippet: clip_snippet(snippet),
            });
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        visit(child, source, refs);
    }
}

fn collect_alias(node: Node, source: &str, refs: &mut FileRefs) {
    match node.kind() {
        "import_specifier" => {
            if let (Some(name), Some(alias)) = (
                node.child_by_field_name("name"),
                node.child_by_field_name("alias"),
            ) {
                let original = text(name, source).trim();
                let alias = text(alias, source).trim();
                if !original.is_empty() && !alias.is_empty() {
                    add_alias(refs, original, alias);
                }
            }
        }
        "aliased_import" => {
            if let (Some(name), Some(alias)) = (
                node.child_by_field_name("name"),
                node.child_by_field_name("alias"),
            ) {
                let original = text(name, source).trim();
                let alias = text(alias, source).trim();
                let last = original.rsplit('.').next().unwrap_or(original);
                if !last.is_empty() && !alias.is_empty() {
                    add_alias(refs, last, alias);
                }
            }
        }
        "export_specifier" => {
            if let (Some(name), Some(alias)) = (
                node.child_by_field_name("name"),
                node.child_by_field_name("alias"),
            ) {
                let original = text(name, source).trim();
                let alias = text(alias, source).trim();
                if !original.is_empty() && !alias.is_empty() {
                    add_alias(refs, original, alias);
                }
            }
        }
        "use_as_clause" => {
            if let (Some(path), Some(alias)) = (
                node.child_by_field_name("path"),
                node.child_by_field_name("alias"),
            ) {
                let original = text(path, source).trim();
                let alias = text(alias, source).trim();
                let last = original.rsplit("::").next().unwrap_or(original);
                if !last.is_empty() && !alias.is_empty() {
                    add_alias(refs, last, alias);
                }
            }
        }
        "import_spec" => {
            if let (Some(name), Some(path)) = (
                node.child_by_field_name("name"),
                node.child_by_field_name("path"),
            ) {
                let alias = text(name, source).trim();
                let path_text = text(path, source).trim().trim_matches(['"', '`']);
                let last = path_text.rsplit('/').next().unwrap_or(path_text);
                if !alias.is_empty() && alias != "_" && alias != "." && !last.is_empty() {
                    add_alias(refs, last, alias);
                }
            }
        }
        _ => {}
    }
}

fn add_alias(refs: &mut FileRefs, original: &str, alias: &str) {
    let entry = refs.aliases.entry(original.to_string()).or_default();
    if !entry.iter().any(|existing| existing == alias) {
        entry.push(alias.to_string());
    }
}

fn text<'a>(node: Node, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or("")
}

fn line_of(node: Node, source: &str) -> usize {
    source[..node.start_byte().min(source.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1
}

fn is_identifier_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_' || ch == '$')
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$')
}

fn clip_snippet(line: &str) -> String {
    const MAX: usize = 120;
    if line.chars().count() <= MAX {
        line.to_string()
    } else {
        let clipped: String = line.chars().take(MAX).collect();
        format!("{clipped}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn ignores_comments_and_strings_and_tracks_ts_alias() {
        let source = r#"
import { greet as hello } from "./helper";
// secret in a comment
const text = "secret in a string";
hello("world");
"#;
        let refs = extract_file_refs(&PathBuf::from("src/main.ts"), source).unwrap();
        let tokens: Vec<&str> = refs.occurrences.iter().map(|o| o.token.as_str()).collect();
        assert!(tokens.contains(&"hello"));
        assert!(tokens.contains(&"greet"));
        assert!(!tokens.contains(&"secret"));
        assert_eq!(
            refs.aliases.get("greet").unwrap(),
            &vec!["hello".to_string()]
        );
    }

    #[test]
    fn tracks_python_rust_and_go_aliases() {
        let py = extract_file_refs(
            &PathBuf::from("app.py"),
            "from pkg.helper import greet as hello\nhello()\n",
        )
        .unwrap();
        assert_eq!(py.aliases.get("greet").unwrap(), &vec!["hello".to_string()]);

        let rs = extract_file_refs(
            &PathBuf::from("src/lib.rs"),
            "use crate::util::greet as hello;\nfn run() { hello(); }\n",
        )
        .unwrap();
        assert_eq!(rs.aliases.get("greet").unwrap(), &vec!["hello".to_string()]);

        let go = extract_file_refs(
            &PathBuf::from("main.go"),
            "package main\nimport greet \"example.com/demo/helper\"\nfunc main() { greet.Run() }\n",
        )
        .unwrap();
        assert_eq!(
            go.aliases.get("helper").unwrap(),
            &vec!["greet".to_string()]
        );
    }
}
