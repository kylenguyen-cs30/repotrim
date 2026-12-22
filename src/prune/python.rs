use tree_sitter::{Node, Parser};

use crate::prune::render_docstring_block;

const INDENT: &str = "    ";

/// Prune Python source to imports, function/method signatures + docstrings,
/// class signatures + docstrings, and top-level simple constants. Function
/// bodies and `if __name__ == "__main__"` blocks are stripped to `…`.
pub fn prune(source: &str) -> String {
    let language: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
    let mut parser = Parser::new();
    if parser.set_language(&language).is_err() {
        return String::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return String::new();
    };

    let root = tree.root_node();
    let mut output = String::new();
    let mut last_was_import = false;
    for child in named_children(root) {
        if child.kind() == "comment" {
            continue;
        }
        if let Some(rendered) = render_top_level(child, source) {
            let is_import = matches!(
                child.kind(),
                "import_statement" | "import_from_statement" | "future_import_statement"
            );
            if !output.is_empty() {
                output.push_str(if is_import && last_was_import {
                    "\n"
                } else {
                    "\n\n"
                });
            }
            output.push_str(&rendered);
            last_was_import = is_import;
        }
    }

    if !output.is_empty() {
        output.push('\n');
    }
    output
}

fn named_children<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

fn node_text(node: Node, source: &str) -> String {
    source
        .get(node.byte_range())
        .unwrap_or("")
        .trim_end()
        .to_string()
}

fn indent(level: usize) -> String {
    INDENT.repeat(level)
}

fn render_top_level(node: Node, source: &str) -> Option<String> {
    match node.kind() {
        "import_statement" | "import_from_statement" | "future_import_statement" => {
            Some(node_text(node, source))
        }
        "function_definition" => Some(render_function(node, source, 0)),
        "class_definition" => Some(render_class(node, source, 0)),
        "decorated_definition" => Some(render_decorated(node, source, 0)),
        "expression_statement" => {
            if is_simple_constant_statement(node) {
                Some(node_text(node, source))
            } else {
                None
            }
        }
        // Includes `if __name__ == "__main__":` and other runtime control flow.
        _ => None,
    }
}

fn render_function(node: Node, source: &str, level: usize) -> String {
    let prefix = indent(level);
    let Some(body) = node.child_by_field_name("body") else {
        return format!("{prefix}{}", node_text(node, source));
    };
    let signature = source
        .get(node.start_byte()..body.start_byte())
        .unwrap_or("")
        .trim_end();
    let block = render_docstring_block(body, source, &format!("{prefix}{INDENT}"));
    format!("{prefix}{signature}\n{block}")
}

fn render_class(node: Node, source: &str, level: usize) -> String {
    let prefix = indent(level);
    let Some(body) = node.child_by_field_name("body") else {
        return format!("{prefix}{}", node_text(node, source));
    };
    let signature = source
        .get(node.start_byte()..body.start_byte())
        .unwrap_or("")
        .trim_end();

    let inner_level = level + 1;
    let inner_prefix = indent(inner_level);
    let mut parts = Vec::new();
    let mut member_count = 0usize;

    if let Some(docstring) = leading_docstring(body, source) {
        parts.push(format!("{inner_prefix}{}", docstring.trim()));
    }

    for child in named_children(body) {
        let rendered = match child.kind() {
            "comment" => continue,
            "function_definition" => Some(render_function(child, source, inner_level)),
            "class_definition" => Some(render_class(child, source, inner_level)),
            "decorated_definition" => Some(render_decorated(child, source, inner_level)),
            _ => None,
        };
        if let Some(rendered) = rendered {
            parts.push(rendered);
            member_count += 1;
        }
    }

    if member_count == 0 {
        parts.push(format!("{inner_prefix}…"));
    }

    format!("{prefix}{signature}\n{}", parts.join("\n\n"))
}

fn render_decorated(node: Node, source: &str, level: usize) -> String {
    let prefix = indent(level);
    let Some(definition) = node.child_by_field_name("definition") else {
        return format!("{prefix}{}", node_text(node, source));
    };

    let mut lines = Vec::new();
    for child in named_children(node) {
        if child.kind() == "decorator" {
            let text = node_text(child, source);
            let mut text_lines = text.lines();
            if let Some(first) = text_lines.next() {
                lines.push(format!("{prefix}{first}"));
                for continuation in text_lines {
                    lines.push(continuation.to_string());
                }
            }
        }
    }

    let rendered_definition = match definition.kind() {
        "function_definition" => render_function(definition, source, level),
        "class_definition" => render_class(definition, source, level),
        _ => format!("{prefix}{}", node_text(definition, source)),
    };
    lines.push(rendered_definition);
    lines.join("\n")
}

/// The leading docstring of a Python block, if its first statement is a
/// string expression.
pub(crate) fn leading_docstring(body: Node, source: &str) -> Option<String> {
    let first = named_children(body)
        .into_iter()
        .find(|child| child.kind() != "comment")?;
    if first.kind() != "expression_statement" {
        return None;
    }
    let expr = named_children(first)
        .into_iter()
        .find(|child| child.kind() != "comment")?;
    if matches!(expr.kind(), "string" | "concatenated_string") {
        source
            .get(expr.byte_range())
            .map(|text| text.trim().to_string())
    } else {
        None
    }
}

fn is_simple_constant_statement(node: Node) -> bool {
    let Some(expr) = named_children(node)
        .into_iter()
        .find(|child| child.kind() != "comment")
    else {
        return false;
    };
    if expr.kind() != "assignment" {
        return false;
    }
    match expr.child_by_field_name("right") {
        Some(right) => is_simple_constant(right),
        None => false,
    }
}

fn is_simple_constant(node: Node) -> bool {
    match node.kind() {
        "string" => named_children(node)
            .into_iter()
            .all(|child| child.kind() != "interpolation"),
        "concatenated_string" => named_children(node)
            .into_iter()
            .all(|child| child.kind() == "string" && is_simple_constant(child)),
        "integer" | "float" | "true" | "false" | "none" => true,
        "list" | "tuple" | "set" | "dictionary" => named_children(node)
            .into_iter()
            .filter(|child| child.kind() != "comment")
            .all(|child| match child.kind() {
                "pair" => {
                    let items: Vec<Node> = named_children(child)
                        .into_iter()
                        .filter(|c| c.kind() != "comment")
                        .collect();
                    items.len() == 2 && items.into_iter().all(is_simple_constant)
                }
                _ => is_simple_constant(child),
            }),
        "parenthesized_expression" => {
            let items: Vec<Node> = named_children(node)
                .into_iter()
                .filter(|child| child.kind() != "comment")
                .collect();
            items.len() == 1 && is_simple_constant(items[0])
        }
        "unary_operator" => {
            let items: Vec<Node> = named_children(node)
                .into_iter()
                .filter(|child| child.kind() != "comment")
                .collect();
            items.len() == 1 && matches!(items[0].kind(), "integer" | "float")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prunes_python_to_signatures_docstrings_and_simple_constants() {
        let source = r#"
import os
from app.models import post

from . import sibling

TITLE = "forum"
LIMITS = {"max": 10, "names": ["a", "b"]}
FLAG = True
EMPTY = None
COMPUTED = compute()
settings = Settings()


def plain(a, b=2):
    return a + b


async def fetch(url: str) -> str:
    """Fetch a page."""
    return await get(url)


@route("/x")
@guard
def decorated(value: int) -> int:
    """Doc for decorated."""
    secret = value * 2
    return secret


class Base:
    pass


class Model(Base, Mixin):
    """A model docstring."""

    @property
    def name(self):
        """Name doc."""
        return self._name

    def save(self, force: bool = False):
        self._secret = "SECRET_BODY"
        return True


if __name__ == "__main__":
    print("SECRET_MAIN")
    plain(1)
"#;
        let pruned = prune(source);

        assert!(pruned.contains("import os"));
        assert!(pruned.contains("from app.models import post"));
        assert!(pruned.contains("from . import sibling"));
        assert!(pruned.contains("TITLE = \"forum\""));
        assert!(pruned.contains("LIMITS = {\"max\": 10, \"names\": [\"a\", \"b\"]}"));
        assert!(pruned.contains("FLAG = True"));
        assert!(pruned.contains("EMPTY = None"));
        assert!(!pruned.contains("COMPUTED"));
        assert!(!pruned.contains("settings"));

        assert!(pruned.contains("def plain(a, b=2):\n    …"));
        assert!(
            pruned.contains(
                "async def fetch(url: str) -> str:\n    \"\"\"Fetch a page.\"\"\"\n    …"
            )
        );
        assert!(pruned.contains("@route(\"/x\")\n@guard\ndef decorated(value: int) -> int:\n    \"\"\"Doc for decorated.\"\"\"\n    …"));
        assert!(pruned.contains("class Base:\n    …"));
        assert!(pruned.contains("class Model(Base, Mixin):\n    \"\"\"A model docstring.\"\"\""));
        assert!(
            pruned.contains(
                "@property\n    def name(self):\n        \"\"\"Name doc.\"\"\"\n        …"
            )
        );
        assert!(pruned.contains("def save(self, force: bool = False):\n        …"));

        for forbidden in [
            "SECRET_BODY",
            "SECRET_MAIN",
            "secret = value",
            "print(",
            "return a + b",
        ] {
            assert!(!pruned.contains(forbidden), "leaked {forbidden}:\n{pruned}");
        }
    }
}
