//! repotrim — trim repository context for LLMs and AI coding harnesses.
//!
//! Module root for the library crate. Future phases add and re-export the
//! language, root, graph, pruning, token, and output modules here.

// Re-exported now so the Phase 1 scaffold compiles cleanly with the
// dependencies that later phases use.
pub use serde;
pub use serde_json;
pub use tiktoken_rs;
pub use tree_sitter;
pub use tree_sitter_python;
pub use tree_sitter_typescript;
