use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use clap::Parser;
use repotrim::{
    ImpactOptions, OutputFile, RepoTrimOptions, analyze_repository_impact, build_graph, count,
    display_path, fence_language, render_file, render_ledger, render_ledger_with_impact,
    render_markdown, trim_repository,
};

/// Trim repository context for LLMs and AI coding harnesses.
#[derive(Debug, Parser)]
#[command(name = "repotrim", version, about)]
struct Cli {
    /// Focal source files whose bodies are kept in full (one or more)
    #[arg(value_name = "FILE", conflicts_with = "repo")]
    files: Vec<PathBuf>,

    /// Trim a whole repository directory into a token-budgeted context bundle
    #[arg(long, value_name = "DIR", conflicts_with = "files")]
    repo: Option<PathBuf>,

    /// Maximum total tokens for --repo mode
    #[arg(
        long,
        value_name = "TOKENS",
        requires = "repo",
        default_value_t = repotrim::DEFAULT_TOKEN_BUDGET
    )]
    budget: usize,

    /// Report potential breaking changes in the working tree
    #[arg(long, requires = "repo")]
    impact: bool,

    /// Git revision to compare the working tree against for --impact
    #[arg(long, value_name = "REV", requires = "impact", default_value = "HEAD")]
    base: String,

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
    if let Some(repo) = cli.repo {
        let trimmed = trim_repository(
            &repo,
            &RepoTrimOptions {
                token_budget: cli.budget,
                ..Default::default()
            },
        )?;
        let impact_report = if cli.impact {
            Some(analyze_repository_impact(
                &repo,
                &ImpactOptions {
                    base_rev: cli.base.clone(),
                    ..Default::default()
                },
            )?)
        } else {
            None
        };
        for warning in &trimmed.warnings {
            eprintln!("warning: {warning}");
        }
        if let Some(report) = &impact_report {
            for warning in &report.warnings {
                eprintln!("warning: {warning}");
            }
        }
        for skipped in &trimmed.skipped {
            eprintln!("skipped: {} ({:?})", skipped.path, skipped.reason);
        }
        if cli.json {
            if let Some(report) = &impact_report {
                println!("{}", render_ledger_with_impact(&trimmed.files, report));
            } else {
                println!("{}", trimmed.to_ledger_json());
            }
        } else {
            print!("{}", trimmed.to_markdown());
            if let Some(report) = &impact_report {
                if !trimmed.files.is_empty() {
                    println!();
                }
                print!("{}", report.to_markdown());
            }
        }
        return Ok(());
    }

    if cli.files.is_empty() {
        return Err(anyhow!(
            "no input files provided; pass FILE... or --repo <DIR>"
        ));
    }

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
