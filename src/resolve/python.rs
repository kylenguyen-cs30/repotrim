use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

/// Tree-sitter query for Python imports: `import a.b`, `import a.b as c`,
/// `from a.b import x`, and relative `from .x import y`.
const PY_IMPORT_QUERY: &str = r#"
(import_from_statement module_name: (dotted_name) @module)
(import_from_statement module_name: (relative_import) @module)
(import_statement name: (dotted_name) @module)
(import_statement name: (aliased_import name: (dotted_name) @module))
"#;

/// Extract imported module names in source order.
pub fn extract_modules(source: &str) -> Vec<String> {
    let language: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
    let mut parser = Parser::new();
    if parser.set_language(&language).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let Ok(query) = Query::new(&language, PY_IMPORT_QUERY) else {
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
            found.push((node.start_byte(), text.to_string()));
        }
    }

    found.sort_by_key(|(offset, _)| *offset);
    found.into_iter().map(|(_, module)| module).collect()
}

/// Resolve every local import of `file` to canonical `.py` paths, deduped in
/// source order. Relative imports resolve against the current package; absolute
/// imports resolve against the nearest ancestor of the file (up to the repo
/// root) that contains the imported module/package. Unresolved (stdlib and
/// third-party) imports are skipped.
pub fn resolve_imports(file: &Path, repo_root: &Path) -> Vec<PathBuf> {
    let Ok(source) = fs::read_to_string(file) else {
        return Vec::new();
    };
    let root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());

    let mut seen = HashSet::new();
    let mut resolved = Vec::new();
    for module in extract_modules(&source) {
        if let Some(path) = resolve_module(&module, &file, &root) {
            if seen.insert(path.clone()) {
                resolved.push(path);
            }
        }
    }
    resolved
}

fn resolve_module(module: &str, file: &Path, repo_root: &Path) -> Option<PathBuf> {
    if module.is_empty() {
        return None;
    }

    if module.starts_with('.') {
        let dots = module.chars().take_while(|c| *c == '.').count();
        let rest = &module[dots..];
        let mut base = file.parent()?.to_path_buf();
        // One leading dot means the current package directory; each additional
        // dot moves up one package level.
        for _ in 1..dots {
            base = base.parent()?.to_path_buf();
        }
        if !base.starts_with(repo_root) {
            return None;
        }
        if rest.is_empty() {
            return resolve_python_file(&base.join("__init__.py"), repo_root);
        }
        let parts: Vec<&str> = rest.split('.').filter(|p| !p.is_empty()).collect();
        return resolve_dotted_under(&base, &parts, repo_root);
    }

    let parts: Vec<&str> = module.split('.').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    let mut current = file.parent()?;
    loop {
        if !current.starts_with(repo_root) {
            return None;
        }
        if let Some(found) = resolve_dotted_under(current, &parts, repo_root) {
            return Some(found);
        }
        if current == repo_root {
            return None;
        }
        current = current.parent()?;
    }
}

fn resolve_dotted_under(base: &Path, parts: &[&str], repo_root: &Path) -> Option<PathBuf> {
    if parts.is_empty() {
        return None;
    }
    let relative: PathBuf = parts.iter().collect();
    let module_file = append_py_extension(&base.join(&relative));
    if let Some(found) = resolve_python_file(&module_file, repo_root) {
        return Some(found);
    }
    resolve_python_file(&base.join(&relative).join("__init__.py"), repo_root)
}

fn append_py_extension(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".py");
    PathBuf::from(os)
}

fn resolve_python_file(candidate: &Path, repo_root: &Path) -> Option<PathBuf> {
    if !candidate.is_file() {
        return None;
    }
    let canonical = fs::canonicalize(candidate).ok()?;
    if canonical.starts_with(repo_root) {
        Some(canonical)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_import_forms_in_order() {
        let source = r#"
import os
import app.models as models, app.config
from app.database.mongodb import Database
from . import sibling
from ..parent.mod import thing
from fastapi import FastAPI
"#;
        let modules = extract_modules(source);
        assert_eq!(
            modules,
            vec![
                "os",
                "app.models",
                "app.config",
                "app.database.mongodb",
                ".",
                "..parent.mod",
                "fastapi",
            ]
        );
    }

    #[test]
    fn resolves_absolute_and_relative_imports() {
        let dir = std::env::temp_dir().join(format!("repotrim-py-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("service/app/models")).unwrap();
        fs::create_dir_all(dir.join("service/app/database")).unwrap();
        fs::write(dir.join("service/requirements.txt"), "").unwrap();
        fs::write(dir.join("service/app/__init__.py"), "").unwrap();
        fs::write(dir.join("service/app/config.py"), "X = 1\n").unwrap();
        fs::write(dir.join("service/app/models/__init__.py"), "").unwrap();
        fs::write(dir.join("service/app/models/post.py"), "class Post: pass\n").unwrap();
        fs::write(dir.join("service/app/database/__init__.py"), "").unwrap();
        fs::write(dir.join("service/app/database/db.py"), "Y = 2\n").unwrap();
        let focal = dir.join("service/app/main.py");
        fs::write(
            &focal,
            r#"
from app.config import X
from app.models import post
from app.database.db import Y
from . import config
from os import path
"#,
        )
        .unwrap();

        let root = dir.canonicalize().unwrap();
        let resolved = resolve_imports(&focal, &root);
        assert_eq!(
            resolved,
            vec![
                root.join("service/app/config.py"),
                root.join("service/app/models/__init__.py"),
                root.join("service/app/database/db.py"),
                root.join("service/app/__init__.py"),
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
