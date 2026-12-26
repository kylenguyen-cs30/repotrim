# Changelog

All notable changes to repotrim are documented here.

## [Unreleased]

### Added

- TypeScript declaration-diff adapter in deep mode: emits `.d.ts` for base worktree and working tree, compares public declarations, and reports confirmed API removals/signature changes.
- Optional Rust `cargo public-api` deep adapter when `cargo-public-api` is installed.
- Additional deep adapter live coverage for TS declaration diff.

## [0.3.0] - 2026-12-25

### Added

- AST-based identifier/reference extraction for impact analysis with comment/string filtering and
  import-alias following (TS/JS, Python, Go, Rust, C/C++, Java, C#).
- Overload-safe API diffing using symbol groups and full signatures; TypeScript export lists,
  Python `__all__`, and Rust `pub use` re-exports.
- Dedicated manifest parsers for TOML (`Cargo.toml`, `pyproject.toml`, `Pipfile`), `pom.xml`,
  Gradle, `setup.cfg`, plus SQL parser-backed destructive DDL detection and AST-based env-var
  detection.
- Risk `evidence` field (`heuristic` vs `confirmed`) and `ToolRun` deep-check reporting.
- Opt-in deep semantic mode: `--deep --allow-toolchain` adapters for `tsc`, `pyright`, `go build`,
  `cargo check`, `javac`, `dotnet build`, and `clang` with offline flags, timeouts, and graceful
  fallback; `--confirmed-only` for CI fail-on.
- Impact accuracy benchmark fixture (`tests/impact_benchmark.rs`), real-commit benchmark script
  (`scripts/real_world_benchmark.py`), deep adapter live tests for pyright/go/javac/dotnet/clang,
  CommonJS export extraction, alias closure across re-export chains, and CI matrix (Linux/macOS/Windows).
- `mypy` fallback for Python deep checks; `compile_commands.json`-driven C/C++ diagnostics;
  Java build-context gating; sensitive env scrubbing for toolchain subprocesses.

## [0.2.0] - 2026-12-25

### Added

- Whole-repository mode via `repotrim --repo <DIR> [--budget N] [--json]` and the
  `repotrim::repo::trim_repository` library API.
- Deep language support with tree-sitter pruning and local dependency resolution for Go, Rust,
  C, C++, Java, C#, HTML, and CSS, alongside TypeScript/JavaScript and Python.
- Deterministic repo walking with `.gitignore` support, lockfile/binary/large-file skipping,
  visited-file caps, priority packing, and a hard token budget with truncation fallback.
- Impact analysis (`--impact`, `--base <REV>`) for potential breaking changes: removed or changed
  public APIs, removed environment variables, dependency manifest changes, destructive SQL,
  caller references, and affected test suggestions.
- CLI flags `--include-callers`, `--stats`, and `--fail-on high|medium|low` for CI workflows.
- Token savings statistics via `--stats` and `trim_repository_with_stats`.
- Stdio MCP server via `repotrim --mcp` with `trim_repository` and `analyze_repository_impact`
  tools for OpenCode and other MCP clients.
- Homebrew tap (`kylenguyen-cs30/tap`), demo GIF, README refresh, MIT license, CI workflow,
  and issue templates.

### Changed

- Extended language detection, fence tags, repo root markers, and entry-point heuristics for the
  new languages.

## [0.1.0] - 2026-12-25

### Added

- Initial release: focal-file CLI and library for TypeScript/JavaScript and Python repositories.
- Local import graph construction, tree-sitter pruning to signatures/types/docstrings, Markdown
  output, and JSON token ledger.
