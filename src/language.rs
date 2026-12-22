use std::path::Path;

/// Source languages supported by repotrim v0.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    TypeScript,
    Python,
}

impl Language {
    /// Detect the language from a file's extension.
    ///
    /// TypeScript/JavaScript extensions map to [`Language::TypeScript`]
    /// (including `.d.ts`, whose final extension is `ts`) and `.py` maps to
    /// [`Language::Python`]. Everything else is unsupported.
    pub fn detect(path: &Path) -> Option<Self> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())?
            .to_ascii_lowercase();
        match ext.as_str() {
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => Some(Self::TypeScript),
            "py" => Some(Self::Python),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn detects_typescript_and_javascript_extensions() {
        for ext in ["ts", "tsx", "js", "jsx", "mjs", "cjs", "d.ts"] {
            let path = PathBuf::from(format!("file.{ext}"));
            assert_eq!(Language::detect(&path), Some(Language::TypeScript), "{ext}");
        }
    }

    #[test]
    fn detects_python() {
        assert_eq!(
            Language::detect(Path::new("app.py")),
            Some(Language::Python)
        );
    }

    #[test]
    fn skips_unsupported_extensions() {
        for ext in ["svelte", "css", "json", "md", "rs", "txt"] {
            let path = PathBuf::from(format!("file.{ext}"));
            assert_eq!(Language::detect(&path), None, "{ext}");
        }
        assert_eq!(Language::detect(Path::new("Makefile")), None);
    }
}
