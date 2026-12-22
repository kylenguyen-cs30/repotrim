use tree_sitter::{Node, Parser};

use crate::prune::{apply_ellipsis_replacements, extract_jsdoc, indent_block};

/// Prune TypeScript/JavaScript source to imports/exports, full interfaces,
/// types, and enums, and signatures + JSDoc for classes, functions, and
/// const/let/var declarations. Bodies and initializers become `…`.
pub fn prune(source: &str, tsx: bool) -> String {
    let language: tree_sitter::Language = if tsx {
        tree_sitter_typescript::LANGUAGE_TSX.into()
    } else {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
    };
    let mut parser = Parser::new();
    if parser.set_language(&language).is_err() {
        return String::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return String::new();
    };

    let root = tree.root_node();
    let children = named_children(root);
    let mut output = String::new();
    let mut prev_end = 0usize;
    let mut last_was_import = false;

    for child in children {
        if child.kind() == "comment" {
            continue;
        }
        let gap = source.get(prev_end..child.start_byte()).unwrap_or("");
        let jsdoc = extract_jsdoc(gap);
        if let Some(rendered) = render_top_level(child, source) {
            let mut block = String::new();
            if let Some(doc) = jsdoc {
                block.push_str(&doc);
                block.push('\n');
            }
            block.push_str(rendered.trim_end());
            let is_import = matches!(child.kind(), "import_statement" | "import_alias");
            if !output.is_empty() {
                output.push_str(if is_import && last_was_import {
                    "\n"
                } else {
                    "\n\n"
                });
            }
            output.push_str(&block);
            last_was_import = is_import;
        }
        prev_end = child.end_byte();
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

fn render_top_level(node: Node, source: &str) -> Option<String> {
    match node.kind() {
        "import_statement" | "import_alias" => Some(node_text(node, source)),
        "export_statement" => render_export(node, source),
        "interface_declaration"
        | "type_alias_declaration"
        | "enum_declaration"
        | "function_signature" => Some(node_text(node, source)),
        "class_declaration" | "abstract_class_declaration" => Some(render_class(node, source)),
        "function_declaration" | "generator_function_declaration" => {
            Some(render_function(node, source))
        }
        "lexical_declaration" | "variable_declaration" => {
            Some(render_variable_declaration(node, source))
        }
        "ambient_declaration" => Some(node_text(node, source)),
        _ => None,
    }
}

fn render_export(node: Node, source: &str) -> Option<String> {
    if let Some(decl) = node.child_by_field_name("declaration") {
        let prefix = source
            .get(node.start_byte()..decl.start_byte())
            .unwrap_or("");
        return match decl.kind() {
            "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration"
            | "function_signature" => Some(node_text(node, source)),
            "class_declaration" | "abstract_class_declaration" => {
                Some(format!("{prefix}{}", render_class(decl, source)))
            }
            "function_declaration" | "generator_function_declaration" => {
                Some(format!("{prefix}{}", render_function(decl, source)))
            }
            "lexical_declaration" | "variable_declaration" => Some(format!(
                "{prefix}{}",
                render_variable_declaration(decl, source)
            )),
            "ambient_declaration" => Some(node_text(node, source)),
            _ => Some(node_text(node, source)),
        };
    }

    // Re-exports (`export * from`, `export { x } from`, `export type ... from`)
    // and local export lists have no declaration and are kept as written.
    if node.child_by_field_name("source").is_some() {
        return Some(node_text(node, source));
    }

    let value = node.child_by_field_name("value");
    match value {
        Some(expr) if !matches!(expr.kind(), "identifier" | "member_expression") => {
            let prefix = source
                .get(node.start_byte()..expr.start_byte())
                .unwrap_or("");
            Some(format!("{}…;", prefix.trim_end()))
        }
        _ => Some(node_text(node, source)),
    }
}

fn node_text(node: Node, source: &str) -> String {
    source
        .get(node.byte_range())
        .unwrap_or("")
        .trim_end()
        .to_string()
}

fn render_function(node: Node, source: &str) -> String {
    match node.child_by_field_name("body") {
        Some(body) => {
            let signature = render_signature_range(source, node, body.start_byte());
            format!("{signature} {{ … }}")
        }
        None => node_text(node, source),
    }
}

/// Render `source[node.start..end]`, replacing default parameter/pattern
/// initializers with `…`.
fn render_signature_range(source: &str, node: Node, end: usize) -> String {
    let start = node.start_byte();
    let mut replacements = Vec::new();
    collect_default_replacements(node, end, &mut replacements);
    apply_ellipsis_replacements(source, start, end, replacements)
        .trim_end()
        .to_string()
}

fn collect_default_replacements(node: Node, end: usize, out: &mut Vec<(usize, usize)>) {
    if node.start_byte() >= end {
        return;
    }
    match node.kind() {
        "required_parameter" | "optional_parameter" => {
            let value = node.child_by_field_name("value");
            let value_range = value.map(|v| (v.start_byte(), v.end_byte()));
            if let Some(range) = value_range
                && range.1 <= end
            {
                out.push(range);
            }
            for child in named_children(node) {
                if Some((child.start_byte(), child.end_byte())) == value_range {
                    continue;
                }
                collect_default_replacements(child, end, out);
            }
        }
        "assignment_pattern" | "object_assignment_pattern" => {
            if let Some(right) = node.child_by_field_name("right")
                && right.end_byte() <= end
            {
                out.push((right.start_byte(), right.end_byte()));
            }
            if let Some(left) = node.child_by_field_name("left") {
                collect_default_replacements(left, end, out);
            }
        }
        _ => {
            for child in named_children(node) {
                collect_default_replacements(child, end, out);
            }
        }
    }
}

fn render_variable_declaration(node: Node, source: &str) -> String {
    let declarators: Vec<Node> = named_children(node)
        .into_iter()
        .filter(|child| child.kind() == "variable_declarator")
        .collect();
    if declarators.is_empty() {
        return node_text(node, source);
    }

    let keyword = source
        .get(node.start_byte()..declarators[0].start_byte())
        .unwrap_or("const")
        .trim_end();
    let rendered: Vec<String> = declarators
        .iter()
        .map(|decl| render_declarator(*decl, source))
        .collect();
    format!("{keyword} {};", rendered.join(", "))
}

fn render_declarator(node: Node, source: &str) -> String {
    let name = node
        .child_by_field_name("name")
        .map(|n| source.get(n.byte_range()).unwrap_or("").to_string())
        .unwrap_or_default();
    let type_text = node
        .child_by_field_name("type")
        .map(|n| source.get(n.byte_range()).unwrap_or("").to_string())
        .unwrap_or_default();

    let Some(value) = node.child_by_field_name("value") else {
        return format!("{name}{type_text}");
    };

    match value.kind() {
        "arrow_function" => {
            if let Some(body) = value.child_by_field_name("body") {
                let signature = render_signature_range(source, value, body.start_byte());
                format!("{name}{type_text} = {signature} …")
            } else {
                format!("{name}{type_text} = …")
            }
        }
        "function_expression" | "function" | "generator_function" => {
            if let Some(body) = value.child_by_field_name("body") {
                let signature = render_signature_range(source, value, body.start_byte());
                format!("{name}{type_text} = {signature} {{ … }}")
            } else {
                format!("{name}{type_text} = …")
            }
        }
        _ => format!("{name}{type_text} = …"),
    }
}

fn render_class(node: Node, source: &str) -> String {
    let Some(body) = node.child_by_field_name("body") else {
        return node_text(node, source);
    };
    let header = source
        .get(node.start_byte()..body.start_byte())
        .unwrap_or("")
        .trim_end()
        .to_string();

    let members = named_children(body);
    let mut rendered_members = Vec::new();
    let mut prev_end = body.start_byte() + 1;
    let mut pending_decorators: Vec<String> = Vec::new();

    for member in members {
        if member.kind() == "comment" {
            continue;
        }
        if member.kind() == "decorator" {
            pending_decorators.push(node_text(member, source));
            prev_end = member.end_byte();
            continue;
        }
        let gap = source.get(prev_end..member.start_byte()).unwrap_or("");
        let jsdoc = extract_jsdoc(gap);
        if let Some(mut rendered) = render_class_member(member, source) {
            if !pending_decorators.is_empty() {
                let decorators = pending_decorators.join("\n");
                rendered = format!("{decorators}\n{rendered}");
                pending_decorators.clear();
            }
            if let Some(doc) = jsdoc {
                rendered = format!("{doc}\n{rendered}");
            }
            rendered_members.push(indent_block(&rendered, "  "));
        }
        prev_end = member.end_byte();
    }

    if rendered_members.is_empty() {
        format!("{header} {{ … }}")
    } else {
        format!("{header} {{\n{}\n}}", rendered_members.join("\n\n"))
    }
}

fn render_class_member(node: Node, source: &str) -> Option<String> {
    match node.kind() {
        "method_definition" => match node.child_by_field_name("body") {
            Some(body) => {
                let signature = render_signature_range(source, node, body.start_byte());
                Some(format!("{signature} {{ … }}"))
            }
            None => Some(node_text(node, source)),
        },
        "method_signature" | "abstract_method_signature" | "index_signature" => {
            Some(node_text(node, source))
        }
        "public_field_definition" => match node.child_by_field_name("value") {
            Some(value) => {
                let prefix = source
                    .get(node.start_byte()..value.start_byte())
                    .unwrap_or("")
                    .trim_end();
                Some(format!("{prefix} …;"))
            }
            None => Some(node_text(node, source)),
        },
        "class_static_block" => Some("static { … }".to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prunes_typescript_to_signatures_and_docs() {
        let source = r#"
import { helper } from "./helper";
import type { Thing } from "./thing";

/** A full interface. */
export interface Options {
  name: string;
  count?: number;
}

export type Id = string | number;

export enum Color {
  Red,
  Blue,
}

/** Adds two numbers. */
export function add(a: number, b: number = 42): number {
  const secret = a + b;
  return secret;
}

/** A class doc. */
export class Service extends Base implements Runnable {
  /** Field doc. */
  private cache: Map<string, number> = new Map();

  /** Method doc. */
  async run(input: Options = { name: "x", count: 1 }): Promise<void> {
    console.log("SECRET_BODY", input);
  }
}

/** Const doc. */
export const handler = ({ fallback = <div>SECRET_JSX</div> }: Options): void => {
  console.log("SECRET_HANDLER");
};

export default handler;
"#;
        let pruned = prune(source, true);

        assert!(pruned.contains("import { helper } from \"./helper\";"));
        assert!(
            pruned.contains("export interface Options {\n  name: string;\n  count?: number;\n}")
        );
        assert!(pruned.contains("export type Id = string | number;"));
        assert!(pruned.contains("export enum Color {\n  Red,\n  Blue,\n}"));
        assert!(pruned.contains(
            "/** Adds two numbers. */\nexport function add(a: number, b: number = …): number { … }"
        ));
        assert!(pruned.contains(
            "/** A class doc. */\nexport class Service extends Base implements Runnable {"
        ));
        assert!(pruned.contains("/** Field doc. */\n  private cache: Map<string, number> = …;"));
        assert!(
            pruned.contains(
                "/** Method doc. */\n  async run(input: Options = …): Promise<void> { … }"
            )
        );
        assert!(pruned.contains(
            "/** Const doc. */\nexport const handler = ({ fallback = … }: Options): void => …;"
        ));
        assert!(pruned.contains("export default handler;"));

        for forbidden in [
            "SECRET_BODY",
            "SECRET_HANDLER",
            "SECRET_JSX",
            "const secret",
            "console.log",
        ] {
            assert!(!pruned.contains(forbidden), "leaked {forbidden}:\n{pruned}");
        }
    }

    #[test]
    fn keeps_reexports_and_drops_runtime_statements() {
        let source = r#"
export * from "./a";
export { b } from "./b";
export type { C } from "./c";
export const value = compute();
doSomething();
"#;
        let pruned = prune(source, false);
        assert!(pruned.contains("export * from \"./a\";"));
        assert!(pruned.contains("export { b } from \"./b\";"));
        assert!(pruned.contains("export type { C } from \"./c\";"));
        assert!(pruned.contains("export const value = …;"));
        assert!(!pruned.contains("doSomething"));
    }
}
