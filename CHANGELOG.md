# Changelog

All notable changes to repotrim are documented here.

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
