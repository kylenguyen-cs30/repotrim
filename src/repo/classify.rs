//! File classification and deterministic prioritisation helpers for repo mode.

use std::path::Path;

/// Hard-skipped directory names. These are never descended into.
pub(crate) fn is_hard_skipped_dir(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        ".git"
            | ".hg"
            | ".svn"
            | "node_modules"
            | "vendor"
            | "target"
            | "dist"
            | "build"
            | "out"
            | "coverage"
            | ".next"
            | ".nuxt"
            | ".svelte-kit"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".pytest_cache"
            | ".mypy_cache"
            | ".ruff_cache"
            | ".tox"
            | ".cache"
            | ".turbo"
            | ".gradle"
            | ".idea"
            | ".vscode"
    )
}

/// Dependency lockfiles are skipped even if their extension looks source-like.
pub(crate) fn is_lockfile(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "cargo.lock"
            | "package-lock.json"
            | "npm-shrinkwrap.json"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "poetry.lock"
            | "pipfile.lock"
            | "uv.lock"
            | "go.sum"
            | "gemfile.lock"
            | "composer.lock"
            | "mix.lock"
            | "podfile.lock"
            | "flake.lock"
            | "bun.lockb"
            | "deno.lock"
            | "package.resolved"
            | "gradle.lockfile"
    )
}

/// High-priority non-code project files included in full when present.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum AllowKind {
    Readme = 0,
    Manifest = 1,
    Dockerfile = 2,
    Workflow = 3,
}

impl AllowKind {
    pub(crate) fn rank(self) -> u8 {
        self as u8
    }
}

/// Return the allowlisted non-code kind for a repo-relative path, if any.
pub(crate) fn allowlisted_kind(rel_path: &str) -> Option<AllowKind> {
    let normalized = rel_path.replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or("");
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");

    if name.starts_with("readme") {
        return Some(AllowKind::Readme);
    }
    if lower.starts_with(".github/workflows/") && matches!(ext, "yml" | "yaml") {
        return Some(AllowKind::Workflow);
    }
    if name == "dockerfile" || name.starts_with("dockerfile.") || name.ends_with(".dockerfile") {
        return Some(AllowKind::Dockerfile);
    }
    let is_manifest = matches!(
        name,
        "package.json"
            | "cargo.toml"
            | "go.mod"
            | "go.work"
            | "pyproject.toml"
            | "setup.py"
            | "setup.cfg"
            | "composer.json"
            | "gemfile"
            | "pom.xml"
            | "build.gradle"
            | "build.gradle.kts"
            | "mix.exs"
            | "pubspec.yaml"
            | "package.swift"
            | "cmakelists.txt"
            | "makefile"
            | "justfile"
            | "procfile"
            | "rakefile"
    ) || (name.starts_with("requirements") && ext == "txt");
    if is_manifest {
        return Some(AllowKind::Manifest);
    }
    None
}

/// Extensions considered source-like / useful text context in generic mode.
pub(crate) fn is_source_like(rel_path: &str) -> bool {
    let normalized = rel_path.replace('\\', "/");
    let name = normalized.rsplit('/').next().unwrap_or("");
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "makefile" | "justfile" | "procfile" | "rakefile" | "gemfile"
    ) {
        return true;
    }
    let ext = Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    matches!(
        ext,
        "ts" | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "py"
            | "pyi"
            | "rs"
            | "go"
            | "java"
            | "kt"
            | "kts"
            | "scala"
            | "sc"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "cxx"
            | "hpp"
            | "hh"
            | "hxx"
            | "cs"
            | "rb"
            | "php"
            | "swift"
            | "m"
            | "mm"
            | "sql"
            | "sh"
            | "bash"
            | "zsh"
            | "ps1"
            | "lua"
            | "ex"
            | "exs"
            | "erl"
            | "hrl"
            | "clj"
            | "cljs"
            | "cljc"
            | "fs"
            | "fsx"
            | "fsi"
            | "vb"
            | "pl"
            | "pm"
            | "r"
            | "dart"
            | "zig"
            | "nim"
            | "jl"
            | "groovy"
            | "gradle"
            | "vue"
            | "svelte"
            | "astro"
            | "html"
            | "htm"
            | "css"
            | "scss"
            | "sass"
            | "less"
            | "xml"
            | "yaml"
            | "yml"
            | "json"
            | "jsonc"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "md"
            | "mdx"
            | "txt"
            | "proto"
            | "graphql"
            | "gql"
            | "tf"
            | "tfvars"
            | "hcl"
            | "nix"
            | "dockerfile"
    )
}

/// Entry-point heuristics used for automatic focal-file selection.
pub(crate) fn is_entrypoint(rel_path: &str) -> bool {
    let normalized = rel_path.replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or("");
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    if !is_source_like(rel_path) {
        return false;
    }
    // Avoid treating style/asset files like app.css as code entry points.
    if matches!(
        ext,
        "css" | "scss" | "sass" | "less" | "md" | "mdx" | "txt" | "json" | "yaml" | "yml"
    ) {
        return false;
    }
    if matches!(ext, "html" | "htm") {
        return stem == "index";
    }
    matches!(
        stem,
        "main" | "index" | "app" | "server" | "manage" | "wsgi" | "asgi" | "cli" | "program"
    ) || name == "lib.rs"
}

/// Tests, fixtures, examples, generated code, and similar low-signal paths.
pub(crate) fn is_low_priority(rel_path: &str) -> bool {
    let normalized = rel_path.replace('\\', "/").to_ascii_lowercase();
    let components: Vec<&str> = normalized.split('/').collect();
    let name = components.last().copied().unwrap_or("");
    let low_dirs = [
        "test",
        "tests",
        "__tests__",
        "fixtures",
        "fixture",
        "examples",
        "example",
        "generated",
        "gen",
        "benchmarks",
        "benchmark",
        "mocks",
        "__mocks__",
        "snapshots",
        "__snapshots__",
    ];
    if components
        .iter()
        .take(components.len().saturating_sub(1))
        .any(|c| low_dirs.contains(c))
    {
        return true;
    }
    name.contains(".test.")
        || name.contains(".spec.")
        || name.ends_with("_test.go")
        || name.ends_with("_test.rs")
        || (name.starts_with("test_") && name.ends_with(".py"))
        || name.starts_with("test_")
        || name.contains(".generated.")
        || name.contains(".min.")
        || name.starts_with("test") && name.ends_with(".go")
}

/// Count path components (used as a deterministic shallower-first tiebreaker).
pub(crate) fn path_depth(rel_path: &str) -> usize {
    rel_path.split('/').filter(|p| !p.is_empty()).count()
}

/// Detect binary data using a NUL byte in the leading window.
pub(crate) fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8192).any(|&b| b == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_allowlisted_project_files() {
        assert_eq!(allowlisted_kind("README.md"), Some(AllowKind::Readme));
        assert_eq!(allowlisted_kind("docs/readme.txt"), Some(AllowKind::Readme));
        assert_eq!(allowlisted_kind("package.json"), Some(AllowKind::Manifest));
        assert_eq!(allowlisted_kind("Cargo.toml"), Some(AllowKind::Manifest));
        assert_eq!(allowlisted_kind("Dockerfile"), Some(AllowKind::Dockerfile));
        assert_eq!(
            allowlisted_kind(".github/workflows/ci.yml"),
            Some(AllowKind::Workflow)
        );
        assert_eq!(allowlisted_kind("src/main.rs"), None);
    }

    #[test]
    fn classifies_entrypoints_and_low_priority_paths() {
        for path in [
            "src/main.ts",
            "src/index.js",
            "app.py",
            "server.go",
            "cmd/api/main.go",
            "manage.py",
            "src/lib.rs",
            "src/main.rs",
            "src/main.cpp",
            "src/Main.java",
            "src/Program.cs",
            "public/index.html",
        ] {
            assert!(is_entrypoint(path), "expected entrypoint: {path}");
        }
        assert!(!is_entrypoint("src/helper.ts"));
        assert!(!is_entrypoint("app.css"));
        assert!(!is_entrypoint("about.html"));
        assert!(!is_entrypoint("package.json"));

        for path in [
            "tests/unit.test.ts",
            "src/app.test.tsx",
            "test_foo.py",
            "pkg/foo_test.go",
            "examples/demo.rs",
            "src/generated/model.rs",
            "fixtures/data.json",
        ] {
            assert!(is_low_priority(path), "expected low priority: {path}");
        }
        assert!(!is_low_priority("src/main.rs"));
    }

    #[test]
    fn detects_lockfiles_binary_and_hard_skipped_dirs() {
        assert!(is_lockfile("Cargo.lock"));
        assert!(is_lockfile("package-lock.json"));
        assert!(is_lockfile("pnpm-lock.yaml"));
        assert!(!is_lockfile("Cargo.toml"));

        assert!(looks_binary(b"abc\0def"));
        assert!(!looks_binary(b"plain utf8 text"));

        for dir in [".git", "node_modules", "vendor", "target", "dist", "build"] {
            assert!(is_hard_skipped_dir(dir), "expected skip dir: {dir}");
        }
        assert!(!is_hard_skipped_dir("src"));
    }
}
