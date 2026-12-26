<h1 align="center">repotrim</h1>

<p align="center"><b>Less context. More signal.</b><br>
Give your coding agents the files that matter—full focal files, pruned dependencies,
and a hard token budget—without dumping an entire repository into the prompt.</p>

<p align="center">
  <a href="https://github.com/kylenguyen-cs30/repotrim/actions/workflows/ci.yml"><img src="https://github.com/kylenguyen-cs30/repotrim/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://crates.io/crates/repotrim"><img src="https://img.shields.io/crates/v/repotrim?color=E4703E&label=crates.io" alt="crates.io version"></a>
  <img src="https://img.shields.io/badge/license-MIT-555" alt="MIT license">
  <img src="https://img.shields.io/badge/rust-edition%202024-orange" alt="Rust edition 2024">
  <img src="https://img.shields.io/badge/homebrew-tap-E4703E" alt="Homebrew tap">
</p>

<p align="center"><b><a href="#quick-start">Install</a></b> · <a href="#usage">Usage</a> · <a href="#languages">Languages</a> · <a href="#library">Library</a> · <a href="#safety">Safety</a></p>

<p align="center">
  <img src="docs/assets/demo.gif" alt="repotrim impact checking an AI code change and listing MCP tools" width="860">
</p>

---

## Why repotrim?

Coding agents are only as good as the context they get. Feed them a whole repository and
you burn tokens on dependencies, lockfiles, tests, and build output. Feed them too little
and they miss how the pieces connect.

**repotrim** finds the files that matter, keeps them whole, trims their local dependencies
to imports, types, and signatures, and packs everything into a deterministic token budget.
It works on a single focal file or an entire repository.

- **Focal files stay full** — entry points and files you choose are passed through untouched.
- **Dependencies get trimmed** — reachable local dependencies keep signatures, types, and
  docstrings; function bodies become `…`.
- **Hard budget** — output never exceeds your token limit (25,000 by default).
- **Whole-repo mode** — point it at any checkout; it walks, ranks, selects, and packs for you.
- **Impact checks** — compare a working tree against git and flag removed or changed public APIs,
  env vars, dependencies, destructive SQL, and affected tests/call sites.
- **MCP ready** — run `repotrim --mcp` as a stdio tool server for OpenCode and other MCP clients.
- **Offline and deterministic** — local filesystem only, no network, byte-identical results.

## Quick start

```sh
brew tap kylenguyen-cs30/tap
brew trust kylenguyen-cs30/tap
brew install repotrim

repotrim --repo . --budget 25000
```

Or with Cargo:

```sh
cargo install repotrim
```

From source:

```sh
cargo install --git https://github.com/kylenguyen-cs30/repotrim
```

## Usage

```sh
# Trim a whole repository into a Markdown context bundle
repotrim --repo /path/to/repo

# Choose a custom token budget and print the JSON ledger instead
repotrim --repo /path/to/repo --budget 12000 --json

# Or keep specific focal files in full and prune their dependencies
repotrim src/main.rs src/lib.rs

# JSON token ledger for focal files
repotrim src/app.ts --json

# Check AI/working-tree edits for potential breaking changes
repotrim --repo . --impact

# Compare against another branch/ref and include the impact report in JSON
repotrim --repo . --impact --base main --json

# Include caller files as focal context, print savings stats, fail CI on high risk
repotrim --repo . --impact --include-callers --stats --fail-on high

# Run as an MCP server over stdio (no localhost port needed)
repotrim --mcp
```

Repo mode walks the repository deterministically, prioritizes README/manifests/workflows
and Dockerfiles, auto-selects entry-point focal files (or uses explicit `focal_files` through
the library), prunes reachable dependencies, and fills the remaining budget in priority
order. Files that do not fit are skipped and recorded; if no source file fits at all,
the highest-priority source is truncated with an explicit marker.

## Impact checks

When an AI agent edits code, `--impact` compares the working tree (staged, unstaged, and untracked
files) against `HEAD` or `--base <REV>` and returns a report of potentially breaking changes:

- Removed public functions, methods, types, properties, constants, and CSS selectors
- Changed public signatures or symbol kinds
- Removed environment variables and dependency manifest removals/version changes
- New destructive SQL (`DROP TABLE`, `ALTER TABLE`, `DROP COLUMN`, `TRUNCATE`)
- Local files and lines that still reference each affected symbol
- Suggested affected test files

The report includes a severity summary and is appended to Markdown output or included under
`"impact"` in `--json` output. Useful flags:

- `--include-callers` — re-run the trim with affected caller files as focal context.
- `--fail-on high|medium|low` — exit non-zero when risks meet the threshold (CI-friendly).
- `--stats` — print original tokens → selected tokens and savings percentage to stderr; also included
  as `"stats"` in `--json` output.

It works offline using the local git checkout and the same supported languages as repo mode.

## MCP server

`repotrim --mcp` starts a stdio MCP server (newline-delimited JSON-RPC 2.0) — **no localhost port or
daemon is required**. The client launches the process and speaks over stdin/stdout.

Tools exposed:

- `trim_repository` — arguments: `repo_root`, optional `token_budget`, `focal_files`,
  `max_visited_files`, `max_file_bytes`, `format` (`markdown` | `json`)
- `analyze_repository_impact` — arguments: `repo_root`, optional `base_rev`, `max_changed_files`,
  `max_references_per_risk`, `format` (`markdown` | `json`)

OpenCode config example (`opencode.json`):

```json
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "repotrim": {
      "type": "local",
      "command": ["repotrim", "--mcp"],
      "enabled": true
    }
  }
}
```

```markdown
## Potential breaking changes

### High · `formatGreeting` in `src/helper.ts`

Public function `formatGreeting` changed signature in `src/helper.ts`.

**Before**

export function formatGreeting(name: string): string

**After**

export function formatGreeting(name: string, loud: boolean): string

**Potential references**

- `src/main.ts:7` — `console.log(formatGreeting(config.name));`
```

The JSON ledger looks like:

```json
{
  "files": [
    { "path": "README.md", "focal": true, "tokens": 312 },
    { "path": "src/main.rs", "focal": true, "tokens": 418 },
    { "path": "src/deps.rs", "focal": false, "tokens": 84 }
  ],
  "total_tokens": 814
}
```

## Languages

| Support | Languages | What happens |
| --- | --- | --- |
| **Deep graph + pruning** | TypeScript/JavaScript, Python, Go, Rust, C, C++, Java, C# | Resolves local imports/modules/includes. Focal files stay full; reachable dependencies keep signatures, types, imports, and docstrings. |
| **Markup + styles** | HTML, CSS | Resolves local scripts, stylesheets, and `@import`s; content stays intact. |
| **Generic repo coverage** | Any other source/text files | Included as deterministic raw context in repo mode, ranked by priority within the budget. |

## How it works

1. **Walk safely** — respects `.gitignore`; skips `.git`, `node_modules`, `vendor`, `target`,
   `dist`, `build`, lockfiles, binary/non-UTF-8 files, and oversized files.
2. **Select focal files** — allowlisted docs/manifests/Dockerfile/workflows rank first, then
   entry points and shallow source files. Dependency graph resolution follows local imports.
3. **Prune dependencies** — non-focal files are trimmed with tree-sitter to signatures and types.
4. **Pack the budget** — greedy priority packing enforces a hard total token cap and records
   skipped files and warnings.
5. **Render** — Markdown with fenced code blocks, or a JSON token ledger.

Defaults: **25,000-token budget**, **5,000 visited files**, **1 MiB max file size**.

## Library

`repotrim` is also a Rust library. The whole-repo entry point returns rendered files, the
token ledger, skipped files, and warnings:

```rust
use std::path::Path;
use repotrim::{RepoTrimOptions, trim_repository};

let trimmed = trim_repository(
    Path::new("."),
    &RepoTrimOptions {
        token_budget: 25_000,
        ..Default::default()
    },
)?;

print!("{}", trimmed.to_markdown());
println!("{}", trimmed.to_ledger_json());
```

For diff-aware impact checks:

```rust
use repotrim::{ImpactOptions, analyze_repository_impact};

let impact = analyze_repository_impact(Path::new("."), &ImpactOptions::default())?;
println!("{}", impact.to_markdown());
```

For token savings statistics, use `trim_repository_with_stats` to also receive `TrimStats`. See
`src/repo/mod.rs` for `RepoTrimOptions`, `TrimmedRepo`, `TrimStats`, `SkipReason`, and
`RepotrimError`, and `src/impact/mod.rs` for `ImpactOptions`, `ImpactReport`, `ImpactSummary`,
`Risk`, and `RiskKind`.

## Safety

- **Local only** — repotrim never makes network calls, clones repositories, or extracts archives.
  It only reads local filesystem paths you pass it.
- **No hidden directories** — repo mode does not read `.git` internals, vendored/build/dependency
  directories, lockfiles, binaries, non-UTF-8 files, or more than the visited-file cap.
- **Opt-in impact analysis** — `--impact` uses the local git CLI to compare working tree changes
  against a base revision; the rest of repotrim never touches git metadata.
- **Budget guarantee** — `total_tokens` never exceeds the configured budget.
- **Deterministic** — same repository and options produce the same file order and content.

## License

[MIT](./LICENSE)
