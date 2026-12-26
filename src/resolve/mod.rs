pub mod c;
pub mod csharp;
pub mod css;
pub mod go;
pub mod html;
pub mod java;
pub mod python;
pub mod rust;
pub mod typescript;

use std::fs;
use std::path::{Path, PathBuf};

pub(crate) fn canonical_inside(candidate: &Path, root: &Path) -> Option<PathBuf> {
    if !candidate.is_file() {
        return None;
    }
    let canonical = fs::canonicalize(candidate).ok()?;
    if canonical.starts_with(root) {
        Some(canonical)
    } else {
        None
    }
}

pub(crate) fn strip_quotes(text: &str) -> &str {
    text.trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim_matches('`')
        .trim()
}
