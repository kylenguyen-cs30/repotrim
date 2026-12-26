use std::path::Path;

/// Source languages supported by repotrim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    TypeScript,
    Python,
    Go,
    Rust,
    C,
    Cpp,
    Java,
    CSharp,
    Html,
    Css,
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
            "go" => Some(Self::Go),
            "rs" => Some(Self::Rust),
            "c" | "h" => Some(Self::C),
            "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => Some(Self::Cpp),
            "java" => Some(Self::Java),
            "cs" => Some(Self::CSharp),
            "html" | "htm" => Some(Self::Html),
            "css" => Some(Self::Css),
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
    fn detects_go_rust_c_family_java_csharp_html_and_css() {
        for (file, expected) in [
            ("main.go", Language::Go),
            ("lib.rs", Language::Rust),
            ("main.c", Language::C),
            ("header.h", Language::C),
            ("main.cpp", Language::Cpp),
            ("header.hpp", Language::Cpp),
            ("Main.java", Language::Java),
            ("Program.cs", Language::CSharp),
            ("index.html", Language::Html),
            ("site.htm", Language::Html),
            ("style.css", Language::Css),
        ] {
            assert_eq!(Language::detect(Path::new(file)), Some(expected), "{file}");
        }
    }

    #[test]
    fn skips_unsupported_extensions() {
        for ext in ["svelte", "json", "md", "rb", "txt"] {
            let path = PathBuf::from(format!("file.{ext}"));
            assert_eq!(Language::detect(&path), None, "{ext}");
        }
        assert_eq!(Language::detect(Path::new("Makefile")), None);
    }
}
