//! Deterministic extraction of public API surface items per supported language.

use std::path::Path;

use tree_sitter::{Node, Parser};

use crate::language::Language;
use crate::prune::prune_source;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApiKind {
    Function,
    Method,
    Type,
    Constant,
    Property,
    Selector,
}

impl ApiKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Method => "method",
            Self::Type => "type",
            Self::Constant => "constant",
            Self::Property => "property",
            Self::Selector => "selector",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiItem {
    pub name: String,
    pub kind: ApiKind,
    pub signature: String,
    pub line: usize,
}

const MAX_SIGNATURE_CHARS: usize = 1200;

pub(crate) fn extract_api(path: &Path, source: &str) -> Vec<ApiItem> {
    let Some(language) = Language::detect(path) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    match language {
        Language::TypeScript => extract_typescript(path, source, &mut items),
        Language::Python => extract_python(path, source, &mut items),
        Language::Go => extract_go(path, source, &mut items),
        Language::Rust => extract_rust(path, source, &mut items),
        Language::C => extract_c_family(path, source, false, &mut items),
        Language::Cpp => extract_c_family(path, source, true, &mut items),
        Language::Java => extract_java(path, source, &mut items),
        Language::CSharp => extract_csharp(path, source, &mut items),
        Language::Css => extract_css(source, &mut items),
        Language::Html => {}
    }
    items.sort_by_key(|item| item.line);
    items
}

fn text<'a>(node: Node, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or("")
}

fn normalize(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(value: String) -> String {
    if value.chars().count() <= MAX_SIGNATURE_CHARS {
        return value;
    }
    let cut: String = value.chars().take(MAX_SIGNATURE_CHARS).collect();
    format!("{cut} …")
}

fn line_of(node: Node, source: &str) -> usize {
    source[..node.start_byte().min(source.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1
}

fn node_text_clipped(node: Node, source: &str) -> String {
    clip(normalize(text(node, source)))
}

fn type_signature(path: &Path, node: Node, source: &str) -> String {
    clip(normalize(&prune_source(path, text(node, source))))
}

fn header_signature(path: &Path, node: Node, source: &str) -> String {
    if let Some(body) = node.child_by_field_name("body") {
        clip(normalize(
            source
                .get(node.start_byte()..body.start_byte())
                .unwrap_or(""),
        ))
    } else {
        clip(normalize(&prune_source(path, text(node, source))))
    }
}

fn child_by_field_text(node: Node, source: &str, field: &str) -> Option<String> {
    node.child_by_field_name(field)
        .map(|child| text(child, source).trim().to_string())
}

fn has_direct_child_kind(node: Node, kind: &str) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|child| child.kind() == kind)
}

fn modifiers_text(node: Node, source: &str) -> String {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|child| child.kind().contains("modifier"))
        .map(|child| text(child, source))
        .collect::<Vec<_>>()
        .join(" ")
}

fn contains_word(haystack: &str, word: &str) -> bool {
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|part| part == word)
}

fn add_item(
    items: &mut Vec<ApiItem>,
    node: Node,
    source: &str,
    name: String,
    kind: ApiKind,
    signature: String,
) {
    if name.is_empty() || signature.is_empty() {
        return;
    }
    items.push(ApiItem {
        name,
        kind,
        signature,
        line: line_of(node, source),
    });
}

fn parse_tree(language: tree_sitter::Language, source: &str) -> Option<tree_sitter::Tree> {
    let mut parser = Parser::new();
    parser.set_language(&language).ok()?;
    parser.parse(source, None)
}

fn named_children<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

// ---------------------------------------------------------------------------
// TypeScript / JavaScript

fn extract_typescript(path: &Path, source: &str, items: &mut Vec<ApiItem>) {
    let Some(tree) = parse_tree(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), source) else {
        return;
    };
    // Only .ts uses the plain grammar; TSX/JSX files parse with the TSX grammar.
    let tree = if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "tsx" | "jsx" | "js" | "mjs" | "cjs"
            )
        }) {
        parse_tree(tree_sitter_typescript::LANGUAGE_TSX.into(), source).unwrap_or(tree)
    } else {
        tree
    };
    for child in named_children(tree.root_node()) {
        if child.kind() == "export_statement"
            && let Some(declaration) = child.child_by_field_name("declaration")
        {
            collect_ts_declaration(path, source, declaration, items, None);
        }
    }
}

fn collect_ts_declaration(
    path: &Path,
    source: &str,
    node: Node,
    items: &mut Vec<ApiItem>,
    parent: Option<&str>,
) {
    match node.kind() {
        "function_declaration" | "generator_function_declaration" | "function_signature" => {
            if let Some(name) = child_by_field_text(node, source, "name") {
                let qualified = qualify(parent, &name);
                let kind = if parent.is_some() {
                    ApiKind::Method
                } else {
                    ApiKind::Function
                };
                add_item(
                    items,
                    node,
                    source,
                    qualified,
                    kind,
                    header_signature(path, node, source),
                );
            }
        }
        "class_declaration" | "abstract_class_declaration" => {
            let Some(name) = child_by_field_text(node, source, "name") else {
                return;
            };
            let qualified = qualify(parent, &name);
            add_item(
                items,
                node,
                source,
                qualified.clone(),
                ApiKind::Type,
                type_signature(path, node, source),
            );
            if let Some(body) = node.child_by_field_name("body") {
                for member in named_children(body) {
                    let member_text = text(member, source).trim_start();
                    let is_private = member_text.starts_with("private ")
                        || member_text.starts_with("protected ")
                        || member_text.starts_with('#');
                    match member.kind() {
                        "method_definition" | "method_signature" | "abstract_method_signature" => {
                            if is_private {
                                continue;
                            }
                            if let Some(method) = child_by_field_text(member, source, "name") {
                                add_item(
                                    items,
                                    member,
                                    source,
                                    format!("{qualified}.{method}"),
                                    ApiKind::Method,
                                    header_signature(path, member, source),
                                );
                            }
                        }
                        "public_field_definition" | "property_signature" => {
                            if member_text.starts_with("private ")
                                || member_text.starts_with("protected ")
                                || member_text.starts_with('#')
                            {
                                continue;
                            }
                            if let Some(field) = child_by_field_text(member, source, "name") {
                                add_item(
                                    items,
                                    member,
                                    source,
                                    format!("{qualified}.{field}"),
                                    ApiKind::Property,
                                    node_text_clipped(member, source),
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        "interface_declaration" | "type_alias_declaration" | "enum_declaration" => {
            if let Some(name) = child_by_field_text(node, source, "name") {
                add_item(
                    items,
                    node,
                    source,
                    qualify(parent, &name),
                    ApiKind::Type,
                    type_signature(path, node, source),
                );
            }
        }
        "lexical_declaration" | "variable_declaration" => {
            let signature = clip(normalize(&prune_source(path, text(node, source))));
            for child in named_children(node) {
                if child.kind() == "variable_declarator"
                    && let Some(name) = child_by_field_text(child, source, "name")
                {
                    add_item(
                        items,
                        child,
                        source,
                        qualify(parent, &name),
                        ApiKind::Constant,
                        signature.clone(),
                    );
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Python

fn extract_python(path: &Path, source: &str, items: &mut Vec<ApiItem>) {
    let Some(tree) = parse_tree(tree_sitter_python::LANGUAGE.into(), source) else {
        return;
    };
    for child in named_children(tree.root_node()) {
        collect_python_definition(path, source, child, None, items);
    }
}

fn python_public(name: &str) -> bool {
    if name.starts_with("__") && name.ends_with("__") {
        return true;
    }
    !name.starts_with('_')
}

fn collect_python_definition(
    path: &Path,
    source: &str,
    node: Node,
    parent: Option<&str>,
    items: &mut Vec<ApiItem>,
) {
    let definition = if node.kind() == "decorated_definition" {
        match node.child_by_field_name("definition") {
            Some(definition) => definition,
            None => return,
        }
    } else {
        node
    };
    match definition.kind() {
        "function_definition" => {
            let Some(name) = child_by_field_text(definition, source, "name") else {
                return;
            };
            if !python_public(&name) {
                return;
            }
            let qualified = qualify(parent, &name);
            let kind = if parent.is_some() {
                ApiKind::Method
            } else {
                ApiKind::Function
            };
            let signature = if let Some(body) = definition.child_by_field_name("body") {
                clip(normalize(
                    source
                        .get(node.start_byte()..body.start_byte())
                        .unwrap_or(""),
                ))
            } else {
                node_text_clipped(node, source)
            };
            add_item(items, node, source, qualified, kind, signature);
        }
        "class_definition" => {
            let Some(name) = child_by_field_text(definition, source, "name") else {
                return;
            };
            if !python_public(&name) {
                return;
            }
            let qualified = qualify(parent, &name);
            add_item(
                items,
                node,
                source,
                qualified.clone(),
                ApiKind::Type,
                type_signature(path, definition, source),
            );
            if let Some(body) = definition.child_by_field_name("body") {
                for child in named_children(body) {
                    if matches!(
                        child.kind(),
                        "function_definition" | "class_definition" | "decorated_definition"
                    ) {
                        collect_python_definition(path, source, child, Some(&qualified), items);
                    }
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Go

fn extract_go(path: &Path, source: &str, items: &mut Vec<ApiItem>) {
    let Some(tree) = parse_tree(tree_sitter_go::LANGUAGE.into(), source) else {
        return;
    };
    for child in named_children(tree.root_node()) {
        match child.kind() {
            "function_declaration" => {
                let Some(name) = child_by_field_text(child, source, "name") else {
                    continue;
                };
                if !name.chars().next().is_some_and(char::is_uppercase) {
                    continue;
                }
                add_item(
                    items,
                    child,
                    source,
                    name,
                    ApiKind::Function,
                    header_signature(path, child, source),
                );
            }
            "method_declaration" => {
                let Some(name) = child_by_field_text(child, source, "name") else {
                    continue;
                };
                if !name.chars().next().is_some_and(char::is_uppercase) {
                    continue;
                }
                let receiver = child_by_field_text(child, source, "receiver")
                    .map(|value| go_receiver_type(&value))
                    .filter(|value| !value.is_empty());
                let qualified = receiver
                    .map(|receiver| format!("{receiver}.{name}"))
                    .unwrap_or(name);
                add_item(
                    items,
                    child,
                    source,
                    qualified,
                    ApiKind::Method,
                    header_signature(path, child, source),
                );
            }
            "type_declaration" => {
                for spec in named_children(child) {
                    if !matches!(spec.kind(), "type_spec" | "type_alias") {
                        continue;
                    }
                    let Some(name) = child_by_field_text(spec, source, "name") else {
                        continue;
                    };
                    if !name.chars().next().is_some_and(char::is_uppercase) {
                        continue;
                    }
                    add_item(
                        items,
                        spec,
                        source,
                        name,
                        ApiKind::Type,
                        clip(normalize(text(spec, source))),
                    );
                }
            }
            _ => {}
        }
    }
}

fn go_receiver_type(receiver: &str) -> String {
    let trimmed = receiver
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')');
    let last = trimmed.split_whitespace().last().unwrap_or(trimmed);
    last.trim_start_matches('*')
        .split('[')
        .next()
        .unwrap_or(last)
        .trim()
        .to_string()
}

// ---------------------------------------------------------------------------
// Rust

fn rust_is_public(node: Node, source: &str) -> bool {
    if has_direct_child_kind(node, "visibility_modifier") {
        return true;
    }
    let prefix = source.get(node.start_byte()..).unwrap_or("").trim_start();
    prefix.starts_with("pub ") || prefix.starts_with("pub(")
}

fn extract_rust(path: &Path, source: &str, items: &mut Vec<ApiItem>) {
    let Some(tree) = parse_tree(tree_sitter_rust::LANGUAGE.into(), source) else {
        return;
    };
    collect_rust_items(path, source, tree.root_node(), items);
}

fn collect_rust_items(path: &Path, source: &str, root: Node, items: &mut Vec<ApiItem>) {
    for child in named_children(root) {
        match child.kind() {
            "function_item" => {
                if !rust_is_public(child, source) {
                    continue;
                }
                if let Some(name) = child_by_field_text(child, source, "name") {
                    add_item(
                        items,
                        child,
                        source,
                        name,
                        ApiKind::Function,
                        header_signature(path, child, source),
                    );
                }
            }
            "struct_item" | "enum_item" | "union_item" | "type_item" => {
                if !rust_is_public(child, source) {
                    continue;
                }
                if let Some(name) = child_by_field_text(child, source, "name") {
                    add_item(
                        items,
                        child,
                        source,
                        name,
                        ApiKind::Type,
                        type_signature(path, child, source),
                    );
                }
            }
            "trait_item" => {
                if !rust_is_public(child, source) {
                    continue;
                }
                if let Some(name) = child_by_field_text(child, source, "name") {
                    add_item(
                        items,
                        child,
                        source,
                        name.clone(),
                        ApiKind::Type,
                        type_signature(path, child, source),
                    );
                    if let Some(body) = child.child_by_field_name("body") {
                        for member in named_children(body) {
                            if matches!(member.kind(), "function_item" | "function_signature_item")
                                && let Some(method) = child_by_field_text(member, source, "name")
                            {
                                add_item(
                                    items,
                                    member,
                                    source,
                                    format!("{name}::{method}"),
                                    ApiKind::Method,
                                    header_signature(path, member, source),
                                );
                            }
                        }
                    }
                }
            }
            "const_item" | "static_item" => {
                if !rust_is_public(child, source) {
                    continue;
                }
                if let Some(name) = child_by_field_text(child, source, "name") {
                    add_item(
                        items,
                        child,
                        source,
                        name,
                        ApiKind::Constant,
                        node_text_clipped(child, source),
                    );
                }
            }
            "impl_item" => {
                let Some(impl_type) = child_by_field_text(child, source, "type") else {
                    continue;
                };
                if let Some(body) = child.child_by_field_name("body") {
                    for member in named_children(body) {
                        if member.kind() != "function_item" || !rust_is_public(member, source) {
                            continue;
                        }
                        if let Some(method) = child_by_field_text(member, source, "name") {
                            add_item(
                                items,
                                member,
                                source,
                                format!("{impl_type}::{method}"),
                                ApiKind::Method,
                                header_signature(path, member, source),
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// C / C++

fn extract_c_family(path: &Path, source: &str, cpp: bool, items: &mut Vec<ApiItem>) {
    let language: tree_sitter::Language = if cpp {
        tree_sitter_cpp::LANGUAGE.into()
    } else {
        tree_sitter_c::LANGUAGE.into()
    };
    let Some(tree) = parse_tree(language, source) else {
        return;
    };
    collect_c_nodes(path, source, tree.root_node(), items);
}

fn collect_c_nodes(path: &Path, source: &str, node: Node, items: &mut Vec<ApiItem>) {
    for child in named_children(node) {
        match child.kind() {
            "function_definition" => {
                if let Some(declarator) = child.child_by_field_name("declarator") {
                    let prefix = source
                        .get(child.start_byte()..declarator.start_byte())
                        .unwrap_or("");
                    if contains_word(prefix, "static") {
                        continue;
                    }
                    if let Some(name) = c_declarator_name(declarator, source) {
                        let signature = if let Some(body) = child.child_by_field_name("body") {
                            clip(normalize(
                                source
                                    .get(child.start_byte()..body.start_byte())
                                    .unwrap_or(""),
                            ))
                        } else {
                            node_text_clipped(child, source)
                        };
                        add_item(items, child, source, name, ApiKind::Function, signature);
                    }
                }
            }
            "declaration" => {
                if let Some(function_declarator) =
                    find_descendant_kind(child, "function_declarator")
                {
                    let prefix = source
                        .get(child.start_byte()..function_declarator.start_byte())
                        .unwrap_or("");
                    if !contains_word(prefix, "static")
                        && let Some(name) = c_declarator_name(function_declarator, source)
                    {
                        add_item(
                            items,
                            child,
                            source,
                            name,
                            ApiKind::Function,
                            node_text_clipped(child, source),
                        );
                        continue;
                    }
                }
                collect_c_nodes(path, source, child, items);
            }
            "struct_specifier" | "class_specifier" | "enum_specifier" => {
                if let Some(name) = child_by_field_text(child, source, "name") {
                    add_item(
                        items,
                        child,
                        source,
                        c_clean_type_name(&name),
                        ApiKind::Type,
                        type_signature(path, child, source),
                    );
                }
            }
            "type_definition" => {
                if let Some(name) = c_type_definition_name(child, source) {
                    add_item(
                        items,
                        child,
                        source,
                        name,
                        ApiKind::Type,
                        type_signature(path, child, source),
                    );
                }
            }
            "linkage_specification" | "preproc_ifdef" | "preproc_if" => {
                collect_c_nodes(path, source, child, items);
            }
            _ => {}
        }
    }
}

fn c_clean_type_name(name: &str) -> String {
    let trimmed = name.trim();
    if let Some((_, last)) = trimmed.rsplit_once("::") {
        last.to_string()
    } else {
        trimmed.to_string()
    }
}

fn c_declarator_name(node: Node, source: &str) -> Option<String> {
    match node.kind() {
        "identifier" | "field_identifier" | "type_identifier" | "destructor_name"
        | "operator_name" => {
            let value = text(node, source).trim();
            (!value.is_empty()).then(|| value.to_string())
        }
        "qualified_identifier" => Some(c_clean_type_name(text(node, source))),
        _ => {
            if let Some(declarator) = node.child_by_field_name("declarator")
                && let Some(name) = c_declarator_name(declarator, source)
            {
                return Some(name);
            }
            for child in named_children(node) {
                if let Some(name) = c_declarator_name(child, source) {
                    return Some(name);
                }
            }
            None
        }
    }
}

fn find_descendant_kind<'tree>(node: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    if node.kind() == kind {
        return Some(node);
    }
    for child in named_children(node) {
        if let Some(found) = find_descendant_kind(child, kind) {
            return Some(found);
        }
    }
    None
}

fn c_type_definition_name(node: Node, source: &str) -> Option<String> {
    if let Some(declarator) = node.child_by_field_name("declarator") {
        return c_declarator_name(declarator, source);
    }
    for child in named_children(node) {
        if child.kind() == "type_identifier" {
            return Some(text(child, source).trim().to_string());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Java

fn extract_java(path: &Path, source: &str, items: &mut Vec<ApiItem>) {
    let Some(tree) = parse_tree(tree_sitter_java::LANGUAGE.into(), source) else {
        return;
    };
    collect_java_nodes(path, source, tree.root_node(), None, items);
}

fn collect_java_nodes(
    path: &Path,
    source: &str,
    node: Node,
    parent: Option<&str>,
    items: &mut Vec<ApiItem>,
) {
    for child in named_children(node) {
        match child.kind() {
            "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "annotation_type_declaration" => {
                let mods = modifiers_text(child, source);
                let is_private = contains_word(&mods, "private");
                let Some(name) = child_by_field_text(child, source, "name") else {
                    continue;
                };
                let qualified = qualify(parent, &name);
                if !is_private {
                    add_item(
                        items,
                        child,
                        source,
                        qualified.clone(),
                        ApiKind::Type,
                        type_signature(path, child, source),
                    );
                }
                if let Some(body) = child.child_by_field_name("body") {
                    collect_java_members(path, source, body, &qualified, items);
                }
            }
            _ => collect_java_nodes(path, source, child, parent, items),
        }
    }
}

fn collect_java_members(
    path: &Path,
    source: &str,
    body: Node,
    parent: &str,
    items: &mut Vec<ApiItem>,
) {
    for child in named_children(body) {
        match child.kind() {
            "method_declaration"
            | "constructor_declaration"
            | "compact_constructor_declaration" => {
                let mods = modifiers_text(child, source);
                if contains_word(&mods, "private") {
                    continue;
                }
                let Some(name) = child_by_field_text(child, source, "name") else {
                    continue;
                };
                add_item(
                    items,
                    child,
                    source,
                    format!("{parent}.{name}"),
                    ApiKind::Method,
                    header_signature(path, child, source),
                );
            }
            "field_declaration" => {
                let mods = modifiers_text(child, source);
                if !contains_word(&mods, "public") {
                    continue;
                }
                for declarator in named_children(child) {
                    if declarator.kind() == "variable_declarator"
                        && let Some(name) = child_by_field_text(declarator, source, "name")
                    {
                        add_item(
                            items,
                            declarator,
                            source,
                            format!("{parent}.{name}"),
                            ApiKind::Property,
                            node_text_clipped(declarator, source),
                        );
                    }
                }
            }
            "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "annotation_type_declaration" => {
                collect_java_nodes(path, source, child, Some(parent), items);
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// C#

fn extract_csharp(path: &Path, source: &str, items: &mut Vec<ApiItem>) {
    let Some(tree) = parse_tree(tree_sitter_c_sharp::LANGUAGE.into(), source) else {
        return;
    };
    collect_csharp_nodes(path, source, tree.root_node(), None, items);
}

fn collect_csharp_nodes(
    path: &Path,
    source: &str,
    node: Node,
    parent: Option<&str>,
    items: &mut Vec<ApiItem>,
) {
    for child in named_children(node) {
        match child.kind() {
            "namespace_declaration" | "file_scoped_namespace_declaration" => {
                collect_csharp_nodes(path, source, child, parent, items);
            }
            "class_declaration"
            | "struct_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration" => {
                let mods = modifiers_text(child, source);
                let is_private = contains_word(&mods, "private");
                let Some(name) = child_by_field_text(child, source, "name") else {
                    continue;
                };
                let qualified = qualify(parent, &name);
                if !is_private {
                    add_item(
                        items,
                        child,
                        source,
                        qualified.clone(),
                        ApiKind::Type,
                        type_signature(path, child, source),
                    );
                }
                if let Some(body) = child.child_by_field_name("body") {
                    collect_csharp_members(path, source, body, &qualified, items);
                }
            }
            _ => {}
        }
    }
}

fn collect_csharp_members(
    path: &Path,
    source: &str,
    body: Node,
    parent: &str,
    items: &mut Vec<ApiItem>,
) {
    for child in named_children(body) {
        match child.kind() {
            "method_declaration"
            | "constructor_declaration"
            | "destructor_declaration"
            | "operator_declaration"
            | "conversion_operator_declaration" => {
                let mods = modifiers_text(child, source);
                if !contains_word(&mods, "public") && !contains_word(&mods, "protected") {
                    continue;
                }
                let name = child_by_field_text(child, source, "name")
                    .unwrap_or_else(|| "operator".to_string());
                add_item(
                    items,
                    child,
                    source,
                    format!("{parent}.{name}"),
                    ApiKind::Method,
                    header_signature(path, child, source),
                );
            }
            "property_declaration" => {
                let mods = modifiers_text(child, source);
                if !contains_word(&mods, "public") && !contains_word(&mods, "protected") {
                    continue;
                }
                if let Some(name) = child_by_field_text(child, source, "name") {
                    add_item(
                        items,
                        child,
                        source,
                        format!("{parent}.{name}"),
                        ApiKind::Property,
                        node_text_clipped(child, source),
                    );
                }
            }
            "class_declaration"
            | "struct_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration" => {
                collect_csharp_nodes(path, source, child, Some(parent), items);
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// CSS

fn extract_css(source: &str, items: &mut Vec<ApiItem>) {
    let Some(tree) = parse_tree(tree_sitter_css::LANGUAGE.into(), source) else {
        return;
    };
    collect_css_selectors(tree.root_node(), source, items);
}

fn collect_css_selectors(node: Node, source: &str, items: &mut Vec<ApiItem>) {
    if matches!(node.kind(), "class_selector" | "id_selector") {
        let name = normalize(text(node, source));
        if !name.is_empty() && !items.iter().any(|item| item.name == name) {
            add_item(
                items,
                node,
                source,
                name,
                ApiKind::Selector,
                "selector".to_string(),
            );
        }
        return;
    }
    for child in named_children(node) {
        collect_css_selectors(child, source, items);
    }
}

fn qualify(parent: Option<&str>, name: &str) -> String {
    match parent {
        Some(parent) => format!("{parent}.{name}"),
        None => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn names(source: &str, file: &str) -> Vec<(String, ApiKind)> {
        extract_api(&PathBuf::from(file), source)
            .into_iter()
            .map(|item| (item.name, item.kind))
            .collect()
    }

    #[test]
    fn extracts_typescript_public_surface() {
        let source = r#"
export interface Options { name: string; }
export type Id = string;
export function add(a: number, b: number): number {
  return a + b;
}
export class Service {
  public run(input: Options): void {
    console.log(input);
  }
  private hidden(): void {}
}
const local = 1;
"#;
        let items = names(source, "src/app.ts");
        assert!(items.contains(&("Options".into(), ApiKind::Type)));
        assert!(items.contains(&("Id".into(), ApiKind::Type)));
        assert!(items.contains(&("add".into(), ApiKind::Function)));
        assert!(items.contains(&("Service".into(), ApiKind::Type)));
        assert!(items.contains(&("Service.run".into(), ApiKind::Method)));
        assert!(!items.iter().any(|(name, _)| name == "hidden"));
        assert!(!items.iter().any(|(name, _)| name == "local"));
    }

    #[test]
    fn extracts_python_public_surface() {
        let source = r#"
class Service:
    def run(self):
        pass

    def _hidden(self):
        pass

def add(a, b):
    return a + b

def _private():
    pass

class _Internal:
    pass
"#;
        let items = names(source, "app.py");
        assert!(items.contains(&("Service".into(), ApiKind::Type)));
        assert!(items.contains(&("Service.run".into(), ApiKind::Method)));
        assert!(items.contains(&("add".into(), ApiKind::Function)));
        assert!(!items.iter().any(|(name, _)| name.contains("hidden")));
        assert!(!items.iter().any(|(name, _)| name == "_private"));
        assert!(!items.iter().any(|(name, _)| name == "_Internal"));
    }

    #[test]
    fn extracts_go_public_surface() {
        let source = r#"
package demo

type Server struct {
    Port int
}

func NewServer() *Server {
    return &Server{}
}

func (s *Server) Start() error {
    return nil
}

func (s *Server) helper() {}

func internal() {}
"#;
        let items = names(source, "server.go");
        assert!(items.contains(&("Server".into(), ApiKind::Type)));
        assert!(items.contains(&("NewServer".into(), ApiKind::Function)));
        assert!(items.contains(&("Server.Start".into(), ApiKind::Method)));
        assert!(!items.iter().any(|(name, _)| name == "helper"));
        assert!(!items.iter().any(|(name, _)| name == "internal"));
    }

    #[test]
    fn extracts_rust_public_surface() {
        let source = r#"
pub struct Server { pub port: u16 }

pub fn build() -> Server {
    Server { port: 8080 }
}

pub trait Runner {
    fn run(&self);
}

impl Server {
    pub fn start(&self) {}
    fn hidden(&self) {}
}

fn private() {}
"#;
        let items = names(source, "src/lib.rs");
        assert!(items.contains(&("Server".into(), ApiKind::Type)));
        assert!(items.contains(&("build".into(), ApiKind::Function)));
        assert!(items.contains(&("Runner".into(), ApiKind::Type)));
        assert!(items.contains(&("Runner::run".into(), ApiKind::Method)));
        assert!(items.contains(&("Server::start".into(), ApiKind::Method)));
        assert!(!items.iter().any(|(name, _)| name == "hidden"));
        assert!(!items.iter().any(|(name, _)| name == "private"));
    }

    #[test]
    fn extracts_c_family_public_surface() {
        let source = r#"
#include <stdio.h>

struct Server { int port; };

int add(int a, int b) {
    return a + b;
}

static int hidden(void) { return 0; }
"#;
        let c = names(source, "src/util.h");
        assert!(c.contains(&("Server".into(), ApiKind::Type)));
        assert!(c.contains(&("add".into(), ApiKind::Function)));
        assert!(!c.iter().any(|(name, _)| name == "hidden"));
    }

    #[test]
    fn extracts_java_public_surface() {
        let source = r#"
package demo;

public class Server {
    public Server(int port) {}

    public int add(int a, int b) {
        return a + b;
    }

    private void hidden() {}
}
"#;
        let items = names(source, "src/main/java/com/demo/Server.java");
        assert!(items.contains(&("Server".into(), ApiKind::Type)));
        assert!(items.contains(&("Server.Server".into(), ApiKind::Method)));
        assert!(items.contains(&("Server.add".into(), ApiKind::Method)));
        assert!(!items.iter().any(|(name, _)| name.contains("hidden")));
    }

    #[test]
    fn extracts_csharp_public_surface() {
        let source = r#"
namespace Demo;

public class Server {
    public int Add(int a, int b) => a + b;
    public string Name { get; set; }
    private void Hidden() {}
}
"#;
        let items = names(source, "src/Server.cs");
        assert!(items.contains(&("Server".into(), ApiKind::Type)));
        assert!(items.contains(&("Server.Add".into(), ApiKind::Method)));
        assert!(items.contains(&("Server.Name".into(), ApiKind::Property)));
        assert!(!items.iter().any(|(name, _)| name.contains("Hidden")));
    }

    #[test]
    fn extracts_css_selectors() {
        let source =
            ".btn { color: red; }\n#nav { display: flex; }\n.card:hover { color: blue; }\n";
        let items = names(source, "site.css");
        assert!(
            items
                .iter()
                .any(|(name, kind)| name == ".btn" && *kind == ApiKind::Selector)
        );
        assert!(
            items
                .iter()
                .any(|(name, kind)| name == "#nav" && *kind == ApiKind::Selector)
        );
    }
}
