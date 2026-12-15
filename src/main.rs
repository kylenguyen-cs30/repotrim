use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use clap::Parser;
use repotrim::{
    OutputFile, build_graph, count, display_path, fence_language, render_file, render_ledger,
    render_markdown,
};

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

    let mut files = Vec::with_capacity(graph.files.len());
    for node in &graph.files {
        let source = fs::read_to_string(&node.path)
            .with_context(|| format!("cannot read {}", node.path.display()))?;
        let content = render_file(&node.path, &source, node.focal);
        let tokens = count(&content);
        files.push(OutputFile {
            path: display_path(&node.path, &graph.root),
            language: fence_language(&node.path),
            content,
            focal: node.focal,
            tokens,
        });
    }

    if cli.json {
        println!("{}", render_ledger(&files));
    } else {
        print!("{}", render_markdown(&files));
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
