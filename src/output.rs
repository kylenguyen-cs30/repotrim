//! Markdown bundle and JSON token-ledger rendering.

use std::path::Path;

use serde_json::json;

/// One file ready for output: its display path, fence language, rendered
/// content (full for focal files, pruned for dependencies), and token count of
/// that rendered content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputFile {
    pub path: String,
    pub language: &'static str,
    pub content: String,
    pub focal: bool,
    pub tokens: usize,
}

/// Code-fence language tag from a file extension or well-known filename.
pub fn fence_language(path: &Path) -> &'static str {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if file_name == "dockerfile" || file_name.starts_with("dockerfile.") {
        return "dockerfile";
    }
    if file_name == "makefile" || file_name == "gnumakefile" {
        return "makefile";
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "ts" => "ts",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" => "js",
        "jsx" => "jsx",
        "py" => "python",
        "pyi" => "python",
        "rs" => "rust",
        "go" => "go",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "scala" | "sc" => "scala",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "cs" => "csharp",
        "rb" => "ruby",
        "php" => "php",
        "swift" => "swift",
        "m" | "mm" => "objc",
        "sql" => "sql",
        "sh" | "bash" | "zsh" => "bash",
        "ps1" => "powershell",
        "lua" => "lua",
        "ex" | "exs" => "elixir",
        "erl" | "hrl" => "erlang",
        "clj" | "cljs" | "cljc" => "clojure",
        "fs" | "fsx" | "fsi" => "fsharp",
        "vb" => "vb",
        "pl" | "pm" => "perl",
        "r" => "r",
        "dart" => "dart",
        "zig" => "zig",
        "nim" => "nim",
        "jl" => "julia",
        "groovy" | "gradle" => "groovy",
        "vue" => "vue",
        "svelte" => "svelte",
        "astro" => "astro",
        "html" | "htm" => "html",
        "css" => "css",
        "scss" => "scss",
        "sass" => "sass",
        "less" => "less",
        "xml" => "xml",
        "yaml" | "yml" => "yaml",
        "json" | "jsonc" => "json",
        "toml" => "toml",
        "ini" | "cfg" | "conf" => "ini",
        "md" | "mdx" => "markdown",
        "txt" => "text",
        "proto" => "protobuf",
        "graphql" | "gql" => "graphql",
        "tf" | "tfvars" => "hcl",
        "hcl" => "hcl",
        "nix" => "nix",
        "env" => "dotenv",
        _ => "",
    }
}

/// Display path relative to the repo root, using `/` separators. Paths outside
/// the root fall back to their absolute path.
pub fn display_path(path: &Path, root: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative.to_string_lossy().replace('\\', "/")
}

/// Render the Markdown bundle: one `## path` header plus a fenced code block
/// per file. The fence automatically grows if the content contains backticks.
pub fn render_markdown(files: &[OutputFile]) -> String {
    let mut out = String::new();
    for (index, file) in files.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let fence = fence_for(&file.content);
        out.push_str("## ");
        out.push_str(&file.path);
        out.push_str("\n\n");
        out.push_str(&fence);
        out.push_str(file.language);
        out.push('\n');
        out.push_str(&file.content);
        if !file.content.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&fence);
        out.push('\n');
    }
    out
}

/// Render the JSON token ledger: per-file token counts plus the summed total.
pub fn render_ledger(files: &[OutputFile]) -> String {
    let entries: Vec<serde_json::Value> = files
        .iter()
        .map(|file| {
            json!({
                "path": file.path,
                "focal": file.focal,
                "tokens": file.tokens,
            })
        })
        .collect();
    let total_tokens: usize = files.iter().map(|file| file.tokens).sum();
    let ledger = json!({
        "files": entries,
        "total_tokens": total_tokens,
    });
    serde_json::to_string_pretty(&ledger).expect("ledger serialization cannot fail")
}

fn fence_for(content: &str) -> String {
    let mut longest = 0usize;
    let mut current = 0usize;
    for ch in content.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    "`".repeat(longest.max(2) + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_files() -> Vec<OutputFile> {
        vec![
            OutputFile {
                path: "src/main.ts".into(),
                language: fence_language(Path::new("src/main.ts")),
                content: "export const x = 1;\n".into(),
                focal: true,
                tokens: 6,
            },
            OutputFile {
                path: "app/models.py".into(),
                language: fence_language(Path::new("app/models.py")),
                content: "class Model:\n    …".into(),
                focal: false,
                tokens: 5,
            },
        ]
    }

    #[test]
    fn renders_markdown_headers_and_fences() {
        let markdown = render_markdown(&sample_files());
        let expected = "## src/main.ts\n\n```ts\nexport const x = 1;\n```\n\n## app/models.py\n\n```python\nclass Model:\n    …\n```\n";
        assert_eq!(markdown, expected);
    }

    #[test]
    fn renders_ledger_with_per_file_and_total_tokens() {
        let ledger = render_ledger(&sample_files());
        let value: serde_json::Value = serde_json::from_str(&ledger).unwrap();
        assert_eq!(value["files"].as_array().unwrap().len(), 2);
        assert_eq!(value["files"][0]["path"], "src/main.ts");
        assert_eq!(value["files"][0]["tokens"], 6);
        assert_eq!(value["files"][0]["focal"], true);
        assert_eq!(value["files"][1]["tokens"], 5);
        assert_eq!(value["files"][1]["focal"], false);
        assert_eq!(value["total_tokens"], 11);
    }

    #[test]
    fn maps_extensions_to_fence_languages() {
        assert_eq!(fence_language(Path::new("a.ts")), "ts");
        assert_eq!(fence_language(Path::new("a.tsx")), "tsx");
        assert_eq!(fence_language(Path::new("a.js")), "js");
        assert_eq!(fence_language(Path::new("a.mjs")), "js");
        assert_eq!(fence_language(Path::new("a.jsx")), "jsx");
        assert_eq!(fence_language(Path::new("a.py")), "python");
    }

    #[test]
    fn maps_additional_languages_and_special_filenames() {
        assert_eq!(fence_language(Path::new("src/main.rs")), "rust");
        assert_eq!(fence_language(Path::new("cmd/main.go")), "go");
        assert_eq!(fence_language(Path::new("App.java")), "java");
        assert_eq!(fence_language(Path::new("Dockerfile")), "dockerfile");
        assert_eq!(
            fence_language(Path::new(".github/workflows/ci.yml")),
            "yaml"
        );
        assert_eq!(fence_language(Path::new("Cargo.toml")), "toml");
        assert_eq!(fence_language(Path::new("README.md")), "markdown");
        assert_eq!(fence_language(Path::new("unknown.binext")), "");
    }

    #[test]
    fn grows_fence_when_content_contains_backticks() {
        let files = vec![OutputFile {
            path: "doc.ts".into(),
            language: "ts",
            content: "const s = \"```nested```\";\n".into(),
            focal: true,
            tokens: 1,
        }];
        let markdown = render_markdown(&files);
        assert!(markdown.contains("````ts\nconst s = \"```nested```\";\n````\n"));
    }
}
