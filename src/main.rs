use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use clap::{Parser, ValueEnum};
use repotrim::{
    ImpactOptions, ImpactReport, OutputFile, RepoTrimOptions, RiskEvidence,
    analyze_repository_impact, build_graph, count, display_path, fence_language, render_file,
    render_ledger, render_markdown, trim_repository, trim_repository_with_stats,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum FailOn {
    Never,
    High,
    Medium,
    Low,
}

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

    /// Include affected caller/reference files as focal context with --impact
    #[arg(long, requires = "impact")]
    include_callers: bool,

    /// Git revision to compare the working tree against for --impact
    #[arg(long, value_name = "REV", requires = "impact", default_value = "HEAD")]
    base: String,

    /// Exit non-zero when impact risks reach this severity
    #[arg(long, value_enum, requires = "impact")]
    fail_on: Option<FailOn>,

    /// Use opt-in deep semantic checks with local language toolchains
    #[arg(long, requires = "impact")]
    deep: bool,

    /// Explicitly allow --deep to spawn local language toolchains
    #[arg(long, requires = "deep")]
    allow_toolchain: bool,

    /// Count only confirmed (toolchain-backed) risks for --fail-on
    #[arg(long, requires = "impact")]
    confirmed_only: bool,

    /// Print token savings statistics to stderr
    #[arg(long, requires = "repo")]
    stats: bool,

    /// Run as an MCP server over stdio (for OpenCode and other MCP clients)
    #[arg(long)]
    mcp: bool,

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

fn should_fail(report: &ImpactReport, threshold: FailOn, confirmed_only: bool) -> bool {
    if threshold == FailOn::Never {
        return false;
    }
    report.risks.iter().any(|risk| {
        if confirmed_only && risk.evidence != RiskEvidence::Confirmed {
            return false;
        }
        match threshold {
            FailOn::Never => false,
            FailOn::High => risk.severity == repotrim::RiskSeverity::High,
            FailOn::Medium => matches!(
                risk.severity,
                repotrim::RiskSeverity::High | repotrim::RiskSeverity::Medium
            ),
            FailOn::Low => true,
        }
    })
}

fn run(cli: Cli) -> Result<()> {
    if cli.mcp {
        if cli.repo.is_some() || !cli.files.is_empty() || cli.impact {
            return Err(anyhow!(
                "--mcp cannot be combined with FILE arguments or repo/impact options"
            ));
        }
        repotrim::mcp::serve_stdio()?;
        return Ok(());
    }

    if let Some(repo) = cli.repo {
        let base_options = RepoTrimOptions {
            token_budget: cli.budget,
            ..Default::default()
        };
        let (mut trimmed, mut stats) = if cli.stats {
            let (trimmed, stats) = trim_repository_with_stats(&repo, &base_options)?;
            (trimmed, Some(stats))
        } else {
            (trim_repository(&repo, &base_options)?, None)
        };
        let impact_report = if cli.impact {
            Some(analyze_repository_impact(
                &repo,
                &ImpactOptions {
                    base_rev: cli.base.clone(),
                    deep: cli.deep,
                    allow_toolchain: cli.allow_toolchain,
                    ..Default::default()
                },
            )?)
        } else {
            None
        };

        if cli.include_callers
            && let Some(report) = &impact_report
        {
            let mut focal_files: Vec<PathBuf> = trimmed
                .files
                .iter()
                .filter(|file| file.focal)
                .map(|file| PathBuf::from(&file.path))
                .collect();
            for risk in &report.risks {
                for reference in &risk.references {
                    let path = PathBuf::from(&reference.path);
                    if !focal_files.contains(&path) {
                        focal_files.push(path);
                    }
                }
            }
            if !focal_files.is_empty() {
                let callers_options = RepoTrimOptions {
                    token_budget: cli.budget,
                    focal_files,
                    ..Default::default()
                };
                if cli.stats {
                    let (new_trimmed, new_stats) =
                        trim_repository_with_stats(&repo, &callers_options)?;
                    trimmed = new_trimmed;
                    stats = Some(new_stats);
                } else {
                    trimmed = trim_repository(&repo, &callers_options)?;
                }
            }
        }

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
            let mut ledger: serde_json::Value;
            ledger = serde_json::from_str(&trimmed.to_ledger_json())?;
            if let Some(object) = ledger.as_object_mut() {
                if let Some(report) = &impact_report {
                    object.insert("impact".to_string(), serde_json::to_value(report)?);
                }
                if let Some(stats) = &stats {
                    object.insert("stats".to_string(), serde_json::to_value(stats)?);
                }
            }
            println!("{}", serde_json::to_string_pretty(&ledger)?);
        } else {
            print!("{}", trimmed.to_markdown());
            if let Some(report) = &impact_report {
                if !trimmed.files.is_empty() {
                    println!();
                }
                print!("{}", report.to_markdown());
            }
        }
        if let Some(stats) = &stats {
            eprintln!("stats: {}", stats.summary_line());
        }
        if let Some(report) = &impact_report
            && let Some(threshold) = cli.fail_on
            && should_fail(report, threshold, cli.confirmed_only)
        {
            return Err(anyhow!(
                "impact check failed: {} high, {} medium, {} low risk(s)",
                report.summary.high,
                report.summary.medium,
                report.summary.low
            ));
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
