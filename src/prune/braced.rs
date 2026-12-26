//! Shared tree-sitter pruner for brace-delimited languages.
//!
//! It keeps declarations, imports, types, comments, and signatures intact while
//! replacing the body block of selected declaration nodes with `{ … }`.

use tree_sitter::{Node, Parser};

/// Prune `source` by replacing `body` fields of nodes whose kind appears in
/// `body_owners` with an ellipsis placeholder.
pub(crate) fn prune(language: tree_sitter::Language, source: &str, body_owners: &[&str]) -> String {
    let mut parser = Parser::new();
    if parser.set_language(&language).is_err() {
        return String::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return String::new();
    };

    let mut replacements: Vec<(usize, usize, &'static str)> = Vec::new();
    collect_replacements(tree.root_node(), body_owners, &mut replacements);
    apply_replacements(source, replacements)
}

fn collect_replacements(
    node: Node,
    body_owners: &[&str],
    out: &mut Vec<(usize, usize, &'static str)>,
) {
    if body_owners.contains(&node.kind())
        && let Some(body) = node.child_by_field_name("body")
    {
        let replacement = if body.kind() == "arrow_expression_clause" {
            "=> …"
        } else {
            "{ … }"
        };
        out.push((body.start_byte(), body.end_byte(), replacement));
        return;
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_replacements(child, body_owners, out);
    }
}

fn apply_replacements(source: &str, mut replacements: Vec<(usize, usize, &str)>) -> String {
    replacements.sort_unstable_by_key(|(start, _, _)| *start);
    let mut output = String::with_capacity(source.len());
    let mut cursor = 0usize;
    for (start, end, replacement) in replacements {
        if start < cursor || end > source.len() || start > end {
            continue;
        }
        if !source.is_char_boundary(start) || !source.is_char_boundary(end) {
            continue;
        }
        output.push_str(&source[cursor..start]);
        output.push_str(replacement);
        cursor = end;
    }
    output.push_str(&source[cursor..]);
    output
}
