//! repotrim — trim repository context for LLMs and AI coding harnesses.
//!
//! Library crate: language detection, repo-root detection, local import graph
//! construction, pruning, token counting, and output rendering.

pub mod graph;
pub mod impact;
pub mod language;
pub mod mcp;
pub mod output;
pub mod prune;
pub mod repo;
pub mod resolve;
pub mod root;
pub mod tokens;

pub use graph::{FileNode, Graph, build_graph};
pub use impact::{
    ImpactError, ImpactOptions, ImpactReport, ImpactSummary, Reference, Risk, RiskEvidence,
    RiskKind, RiskSeverity, ToolRun, analyze_repository_impact, render_ledger_with_impact,
};
pub use language::Language;
pub use output::{OutputFile, display_path, fence_language, render_ledger, render_markdown};
pub use prune::render_file;
pub use repo::{
    DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_VISITED_FILES, DEFAULT_TOKEN_BUDGET, RepoTrimOptions,
    RepotrimError, SkipReason, SkippedFile, TRUNCATION_MARKER, TrimStats, TrimmedRepo,
    trim_repository, trim_repository_with_stats,
};
pub use root::{TsConfig, find_repo_root};
pub use tokens::count;

// Re-exported dependencies used by the library modules.
pub use serde;
pub use serde_json;
pub use tiktoken_rs;
pub use tree_sitter;
pub use tree_sitter_python;
pub use tree_sitter_typescript;
