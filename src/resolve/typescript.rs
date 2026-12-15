use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

use crate::root::TsConfig;

/// Tree-sitter query for every TypeScript/JavaScript edge form in v0.1:
/// static imports (including `import type` and side-effect imports), re-exports
/// (`export * from`, `export { x } from`, `export type ... from`), and dynamic
/// `import()`.
const TS_IMPORT_QUERY: &str = r#"
(import_statement source: (string) @source)
(export_statement source: (string) @source)
(call_expression
  function: (import)
  arguments: (arguments . (string) @source))
(call_expression
  function: (import)
  arguments: (arguments . (template_string) @source))
"#;

/// Extension search order for extensionless TS/JS specifiers and index files.
const RESOLVE_EXTENSIONS: [&str; 7] = ["ts", "tsx", "d.ts", "js", "jsx", "mjs", "cjs"];
const JS_EXTENSIONS: [&str; 4] = ["js", "jsx", "mjs", "cjs"];
const SUPPORTED_EXTENSIONS: [&str; 7] = ["ts", "tsx", "d.ts", "js", "jsx", "mjs", "cjs"];

/// Extract raw import/export specifier strings from TS/JS source, in source
/// order. `tsx` selects the TSX grammar (used for `.tsx` and JS/JSX files).
pub fn extract_specifiers(source: &str, tsx: bool) -> Vec<String> {
    let language: tree_sitter::Language = if tsx {
        tree_sitter_typescript::LANGUAGE_TSX.into()
    } else {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
    };

    let mut parser = Parser::new();
    if parser.set_language(&language).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let Ok(query) = Query::new(&language, TS_IMPORT_QUERY) else {
        return Vec::new();
    };

    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, tree.root_node(), source.as_bytes());
    let mut found: Vec<(usize, String)> = Vec::new();

    while let Some(m) = matches.next() {
        for capture in m.captures() {
            let node = capture.node;
            let Ok(text) = node.utf8_text(source.as_bytes()) else {
                continue;
            };
            if let Some(specifier) = unquote_specifier(text, node.kind()) {
                found.push((node.start_byte(), specifier));
            }
        }
    }

    found.sort_by_key(|(offset, _)| *offset);
    found.into_iter().map(|(_, spec)| spec).collect()
}

fn unquote_specifier(text: &str, kind: &str) -> Option<String> {
    if kind == "template_string" {
        let inner = text.strip_prefix('`')?.strip_suffix('`')?;
        if inner.contains("${") {
            return None;
        }
        return Some(inner.to_string());
    }
    let inner = text
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| text.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))?;
    Some(inner.to_string())
}

/// Resolve every local import of `file` to canonical file paths, deduped in
/// source order. External bare specifiers and unsupported extensions are
/// skipped.
pub fn resolve_imports(file: &Path, repo_root: &Path, config: &TsConfig) -> Vec<PathBuf> {
    let Ok(source) = fs::read_to_string(file) else {
        return Vec::new();
    };
    let root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let tsx = matches!(ext.as_str(), "tsx" | "jsx" | "js" | "mjs" | "cjs");

    let mut seen = HashSet::new();
    let mut resolved = Vec::new();
    for specifier in extract_specifiers(&source, tsx) {
        if let Some(path) = resolve_specifier(&specifier, file, &root, config) {
            if seen.insert(path.clone()) {
                resolved.push(path);
            }
        }
    }
    resolved
}

fn resolve_specifier(
    specifier: &str,
    file: &Path,
    repo_root: &Path,
    config: &TsConfig,
) -> Option<PathBuf> {
    if specifier.is_empty() {
        return None;
    }

    if is_relative(specifier) {
        let parent = file.parent()?;
        return resolve_path_candidates(&parent.join(specifier), repo_root);
    }

    // Anything else is either a tsconfig alias/baseUrl path or an external bare
    // specifier. Aliases only count as local when they resolve to a local file.
    if specifier.starts_with('/') {
        return None;
    }
    for candidate in config.candidate_paths(specifier) {
        if let Some(path) = resolve_path_candidates(&candidate, repo_root) {
            return Some(path);
        }
    }
    None
}

fn is_relative(specifier: &str) -> bool {
    specifier == "."
        || specifier == ".."
        || specifier.starts_with("./")
        || specifier.starts_with("../")
}

fn resolve_path_candidates(base: &Path, repo_root: &Path) -> Option<PathBuf> {
    let ext = base
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);

    if let Some(ext) = &ext {
        if !SUPPORTED_EXTENSIONS.contains(&ext.as_str()) {
            return None;
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    match ext.as_deref() {
        Some(existing) if JS_EXTENSIONS.contains(&existing) => {
            // TypeScript ESM-style imports (`./foo.js`) resolve to the source
            // file (`./foo.ts`) first, then fall back to the literal JS file.
            let stem = base.with_extension("");
            for extension in RESOLVE_EXTENSIONS {
                candidates.push(append_extension(&stem, extension));
            }
        }
        Some(_) => {
            candidates.push(base.to_path_buf());
        }
        None => {
            for extension in RESOLVE_EXTENSIONS {
                candidates.push(append_extension(base, extension));
            }
            for extension in RESOLVE_EXTENSIONS {
                candidates.push(base.join(format!("index.{extension}")));
            }
        }
    }

    for candidate in candidates {
        if candidate.is_file() {
            let Ok(canonical) = fs::canonicalize(&candidate) else {
                continue;
            };
            if canonical.starts_with(repo_root) {
                return Some(canonical);
            }
        }
    }
    None
}

fn append_extension(path: &Path, extension: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".");
    os.push(extension);
    PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_all_edge_forms_in_source_order() {
        let source = r#"
import a from "./a";
import type { B } from './b';
import "./side-effect";
export * from "./c";
export { d } from "./d";
export type { E } from "./e";
const lazy = () => import("./lazy");
const templated = import(`./templated`);
const dyn = import(name);
"#;
        let specs = extract_specifiers(source, true);
        assert_eq!(
            specs,
            vec![
                "./a",
                "./b",
                "./side-effect",
                "./c",
                "./d",
                "./e",
                "./lazy",
                "./templated",
            ]
        );
    }

    #[test]
    fn resolves_aliases_extensions_and_skips_external_and_unsupported() {
        let dir = std::env::temp_dir().join(format!("repotrim-ts-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("app/lib")).unwrap();
        fs::create_dir_all(dir.join("app/components")).unwrap();
        fs::write(dir.join("package.json"), "{}").unwrap();
        fs::write(
            dir.join("tsconfig.json"),
            r#"{ // comment
                "compilerOptions": { "paths": { "@/*": ["./*"] } }
            }"#,
        )
        .unwrap();
        fs::write(dir.join("app/lib/axios.ts"), "export const api = {};").unwrap();
        fs::write(
            dir.join("app/components/Card.tsx"),
            "export const Card = () => null;",
        )
        .unwrap();
        fs::write(dir.join("app/components/Button.js"), "export const b = 1;").unwrap();
        fs::write(dir.join("app/data.json"), "{}").unwrap();
        fs::write(dir.join("app/style.css"), "body {}").unwrap();
        let focal = dir.join("app/page.tsx");
        fs::write(
            &focal,
            r#"
import { api } from "@/app/lib/axios";
import { Card } from "@/app/components/Card";
import { b } from "./components/Button.js";
import data from "./data.json";
import "./style.css";
import React from "react";
"#,
        )
        .unwrap();

        let root = dir.canonicalize().unwrap();
        let config = TsConfig::load(&root);
        let resolved = resolve_imports(&focal, &root, &config);
        assert_eq!(
            resolved,
            vec![
                root.join("app/lib/axios.ts"),
                root.join("app/components/Card.tsx"),
                root.join("app/components/Button.js"),
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
