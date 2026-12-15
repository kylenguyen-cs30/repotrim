use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use clap::Parser;
use repotrim::{build_graph, render_file};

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

    // Phase 3 stub: print each reachable file, full for focal files and pruned
    // for dependencies. The Markdown bundle / `--json` ledger arrive in Phase 4.
    let _ = cli.json;
    for file in &graph.files {
        let source = fs::read_to_string(&file.path)
            .with_context(|| format!("cannot read {}", file.path.display()))?;
        let rendered = render_file(&file.path, &source, file.focal);
        println!("== {} ==", file.path.display());
        print!("{rendered}");
        if !rendered.ends_with('\n') {
            println!();
        }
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
