//! Pruning of non-focal dependency files to signatures, types, and docstrings.

mod braced;
pub mod c;
pub mod cpp;
pub mod csharp;
pub mod css;
pub mod go;
pub mod html;
pub mod java;
pub mod python;
pub mod rust;
pub mod typescript;

use std::path::Path;

use crate::language::Language;

/// Render one file for the bundle: focal files pass through completely
/// untouched; every other supported file is pruned.
pub fn render_file(path: &Path, source: &str, focal: bool) -> String {
    if focal {
        source.to_string()
    } else {
        prune_source(path, source)
    }
}

/// Prune a non-focal source file based on its extension.
pub fn prune_source(path: &Path, source: &str) -> String {
    match Language::detect(path) {
        Some(Language::TypeScript) => {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let tsx = matches!(ext.as_str(), "tsx" | "jsx" | "js" | "mjs" | "cjs");
            typescript::prune(source, tsx)
        }
        Some(Language::Python) => python::prune(source),
        Some(Language::Go) => go::prune(source),
        Some(Language::Rust) => rust::prune(source),
        Some(Language::C) => c::prune(source),
        Some(Language::Cpp) => cpp::prune(source),
        Some(Language::Java) => java::prune(source),
        Some(Language::CSharp) => csharp::prune(source),
        Some(Language::Html) => html::prune(source),
        Some(Language::Css) => css::prune(source),
        None => source.to_string(),
    }
}

/// Shared helper: replace non-overlapping byte ranges inside
/// `source[start..end]` with `…`. Used to strip parameter defaults and class
/// field initializers while keeping the surrounding signature.
pub(crate) fn apply_ellipsis_replacements(
    source: &str,
    start: usize,
    end: usize,
    mut replacements: Vec<(usize, usize)>,
) -> String {
    replacements.sort_unstable_by_key(|(s, _)| *s);
    let mut out = String::new();
    let mut cursor = start;
    for (rep_start, rep_end) in replacements {
        if rep_start < cursor || rep_start < start || rep_end > end {
            continue;
        }
        out.push_str(&source[cursor..rep_start]);
        out.push('…');
        cursor = rep_end;
    }
    out.push_str(&source[cursor..end]);
    out
}

/// Shared helper: collect the JSDoc block comments (`/** ... */`) in the gap
/// between the previous top-level/member node and the declaration being
/// rendered.
pub(crate) fn extract_jsdoc(gap: &str) -> Option<String> {
    let mut blocks = Vec::new();
    let mut cursor = 0;
    while let Some(rel_start) = gap[cursor..].find("/**") {
        let start = cursor + rel_start;
        let Some(rel_end) = gap[start + 3..].find("*/") else {
            break;
        };
        let end = start + 3 + rel_end + 2;
        blocks.push(gap[start..end].trim_end().to_string());
        cursor = end;
    }
    if blocks.is_empty() {
        None
    } else {
        Some(blocks.join("\n"))
    }
}

/// Shared helper: render a Python block body as a docstring (if the first
/// statement is a string expression) plus an ellipsis placeholder, at the
/// given indentation string.
pub(crate) fn render_docstring_block(
    body: tree_sitter::Node,
    source: &str,
    indent: &str,
) -> String {
    let mut lines = Vec::new();
    if let Some(docstring) = python::leading_docstring(body, source) {
        lines.push(format!("{indent}{}", docstring.trim()));
    }
    lines.push(format!("{indent}…"));
    lines.join("\n")
}

/// Indent every non-empty line in `text` by `indent`.
pub(crate) fn indent_block(text: &str, indent: &str) -> String {
    text.lines()
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else {
                format!("{indent}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn focal_files_pass_through_untouched() {
        let source = "\n// exact focal source\nfunction f() {\n  return 1;\n}\n\n";
        let ts = render_file(Path::new("focal.ts"), source, true);
        assert_eq!(ts, source);
        let py = render_file(Path::new("focal.py"), source, true);
        assert_eq!(py, source);
    }

    #[test]
    fn dependency_files_are_pruned() {
        let ts_source = "function f() {\n  return 1;\n}\n";
        let ts = render_file(Path::new("dep.ts"), ts_source, false);
        assert_eq!(ts.trim(), "function f() { … }");

        let py_source = "def f():\n    return 1\n";
        let py = render_file(Path::new("dep.py"), py_source, false);
        assert_eq!(py.trim(), "def f():\n    …");
    }
}
