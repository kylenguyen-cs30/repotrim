//! Minimal Model Context Protocol (MCP) server over stdio.
//!
//! Run with `repotrim --mcp`. Messages are newline-delimited JSON-RPC 2.0,
//! matching the MCP stdio transport. No localhost port or daemon is required.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::impact::{ImpactOptions, analyze_repository_impact};
use crate::repo::{
    DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_VISITED_FILES, DEFAULT_TOKEN_BUDGET, RepoTrimOptions,
    trim_repository,
};

/// Serve MCP JSON-RPC requests on stdin/stdout until EOF.
pub fn serve_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_message(&line) {
            writeln!(stdout, "{response}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

fn handle_message(line: &str) -> Option<Value> {
    let request: Value = match serde_json::from_str(line) {
        Ok(request) => request,
        Err(error) => {
            return Some(error_response(
                Value::Null,
                -32700,
                format!("Parse error: {error}"),
            ));
        }
    };
    let method = request.get("method").and_then(Value::as_str)?;
    let id = request.get("id").cloned();
    // Notifications have no id and must not receive a response.
    let id = id?;

    let outcome = match method {
        "initialize" => Ok(initialize_result(request.get("params"))),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => call_tool(request.get("params")),
        _ => Err((-32601, format!("Method not found: {method}"))),
    };
    match outcome {
        Ok(result) => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        })),
        Err((code, message)) => Some(error_response(id, code, message)),
    }
}

fn error_response(id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

fn initialize_result(params: Option<&Value>) -> Value {
    let protocol_version = params
        .and_then(|params| params.get("protocolVersion"))
        .and_then(Value::as_str)
        .unwrap_or("2024-11-05");
    json!({
        "protocolVersion": protocol_version,
        "capabilities": {
            "tools": { "listChanged": false }
        },
        "serverInfo": {
            "name": "repotrim",
            "version": env!("CARGO_PKG_VERSION")
        }
    })
}

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "trim_repository",
            "description": "Trim a local repository or focal files into a deterministic, token-budgeted context bundle. Returns Markdown by default or a JSON token ledger with format='json'.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo_root": {
                        "type": "string",
                        "description": "Path to a local repository directory."
                    },
                    "token_budget": {
                        "type": "integer",
                        "description": "Hard total token budget (default 25000)."
                    },
                    "focal_files": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional explicit focal files relative to repo_root. Overrides automatic focal selection."
                    },
                    "max_visited_files": {
                        "type": "integer",
                        "description": "Maximum files visited while walking the repository (default 5000)."
                    },
                    "max_file_bytes": {
                        "type": "integer",
                        "description": "Maximum size in bytes for an individual file."
                    },
                    "format": {
                        "type": "string",
                        "enum": ["markdown", "json"],
                        "description": "Output format (default markdown)."
                    }
                },
                "required": ["repo_root"]
            }
        }),
        json!({
            "name": "analyze_repository_impact",
            "description": "Compare a local git working tree against HEAD or a base revision and report potential breaking changes: removed/changed public APIs, removed env vars, dependency changes, destructive SQL, and affected tests/references.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo_root": {
                        "type": "string",
                        "description": "Path to a local git repository directory."
                    },
                    "base_rev": {
                        "type": "string",
                        "description": "Git revision to compare against (default HEAD)."
                    },
                    "max_changed_files": {
                        "type": "integer",
                        "description": "Maximum changed files to analyze (default 500)."
                    },
                    "max_references_per_risk": {
                        "type": "integer",
                        "description": "Maximum reference sites recorded per risk (default 10)."
                    },
                    "deep": {
                        "type": "boolean",
                        "description": "Enable opt-in deep semantic checks using local toolchains."
                    },
                    "allow_toolchain": {
                        "type": "boolean",
                        "description": "Explicitly allow deep mode to spawn local compiler/typechecker commands."
                    },
                    "tool_timeout_secs": {
                        "type": "integer",
                        "description": "Timeout in seconds for each deep toolchain command (default 60)."
                    },
                    "format": {
                        "type": "string",
                        "enum": ["markdown", "json"],
                        "description": "Output format (default markdown)."
                    }
                },
                "required": ["repo_root"]
            }
        }),
    ]
}

fn call_tool(params: Option<&Value>) -> Result<Value, (i64, String)> {
    let params = params.ok_or((-32602, "Missing params".to_string()))?;
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or((-32602, "Missing tool name".to_string()))?;
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !arguments.is_object() {
        return Err((-32602, "arguments must be an object".to_string()));
    }
    match name {
        "trim_repository" => Ok(call_trim(&arguments)),
        "analyze_repository_impact" => Ok(call_impact(&arguments)),
        other => Err((-32602, format!("Unknown tool: {other}"))),
    }
}

fn tool_text(text: String, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error,
    })
}

fn required_repo_root(arguments: &Value) -> Result<PathBuf, String> {
    arguments
        .get("repo_root")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| "missing required string argument `repo_root`".to_string())
}

fn optional_usize(arguments: &Value, key: &str, default: usize) -> Result<usize, String> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .map(|value| value as usize)
            .ok_or_else(|| format!("argument `{key}` must be a non-negative integer")),
    }
}

fn format_arg(arguments: &Value) -> String {
    arguments
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or("markdown")
        .to_ascii_lowercase()
}

fn call_trim(arguments: &Value) -> Value {
    let result = (|| -> Result<String, String> {
        let root = required_repo_root(arguments)?;
        let token_budget = optional_usize(arguments, "token_budget", DEFAULT_TOKEN_BUDGET)?;
        let max_visited_files =
            optional_usize(arguments, "max_visited_files", DEFAULT_MAX_VISITED_FILES)?;
        let max_file_bytes = optional_usize(arguments, "max_file_bytes", DEFAULT_MAX_FILE_BYTES)?;
        let focal_files = match arguments.get("focal_files") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(PathBuf::from)
                        .ok_or_else(|| "focal_files must contain strings".to_string())
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => return Err("focal_files must be an array of strings".to_string()),
        };
        let trimmed = trim_repository(
            &root,
            &RepoTrimOptions {
                token_budget,
                focal_files,
                max_visited_files,
                max_file_bytes,
            },
        )
        .map_err(|error| error.to_string())?;
        Ok(if format_arg(arguments) == "json" {
            trimmed.to_ledger_json()
        } else {
            trimmed.to_markdown()
        })
    })();
    match result {
        Ok(text) => tool_text(text, false),
        Err(error) => tool_text(format!("repotrim error: {error}"), true),
    }
}

fn call_impact(arguments: &Value) -> Value {
    let result = (|| -> Result<String, String> {
        let root = required_repo_root(arguments)?;
        let base_rev = arguments
            .get("base_rev")
            .and_then(Value::as_str)
            .unwrap_or("HEAD")
            .to_string();
        let mut options = ImpactOptions {
            base_rev,
            ..Default::default()
        };
        options.max_changed_files =
            optional_usize(arguments, "max_changed_files", options.max_changed_files)?;
        options.max_references_per_risk = optional_usize(
            arguments,
            "max_references_per_risk",
            options.max_references_per_risk,
        )?;
        options.deep = arguments
            .get("deep")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        options.allow_toolchain = arguments
            .get("allow_toolchain")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        options.tool_timeout_secs = optional_usize(
            arguments,
            "tool_timeout_secs",
            options.tool_timeout_secs as usize,
        )? as u64;
        let report =
            analyze_repository_impact(&root, &options).map_err(|error| error.to_string())?;
        Ok(if format_arg(arguments) == "json" {
            report.to_json()
        } else {
            report.to_markdown()
        })
    })();
    match result {
        Ok(text) => tool_text(text, false),
        Err(error) => tool_text(format!("repotrim error: {error}"), true),
    }
}
