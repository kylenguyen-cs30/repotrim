use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use clap::Parser;
use repotrim::build_graph;

/// Trim repository context for LLMs and AI coding harnesses.
#[derive(Debug, Parser)]
#[command(name = "repotrim", version, about)]
struct Cli {
    /// Focal source files whose bodies are kept in full (one or more)
    #[arg(value_name = "FILE", required = true)]
    files: Vec<PathBuf>,

    /// Print the JSON token ledger instead of the Markdown bundle
    #[arg(long)]
    json: bool,
}

fn resolve_files(files: &[PathBuf]) -> Result<Vec<PathBuf>> {
    files
        .iter()
        .map(|path| match path.canonicalize() {
            Ok(resolved) => Ok(resolved),
            Err(err) if err.kind() == ErrorKind::NotFound => {
                Err(anyhow!("file not found: {}", path.display()))
            }
            Err(err) => Err(anyhow!("cannot access {}: {}", path.display(), err)),
        })
        .collect()
}

fn run(cli: Cli) -> Result<()> {
    let resolved = resolve_files(&cli.files)?;
    let graph = build_graph(&resolved)?;

    // Phase 2 stub: print the resolved local dependency closure, focal files
    // first in input order, then BFS discovery order. Pruning, tokens, and the
    // `--json` ledger arrive in later phases.
    let _ = cli.json;
    for file in &graph.files {
        println!("{}", file.path.display());
    }

    Ok(())
}

fn main() {
    let cli = Cli::parse();
    if let Err(err) = run(cli) {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}
