//! Offline impact analysis for code recently written or modified in a working tree.
//!
//! `analyze_repository_impact` compares the current working tree (including
//! untracked files) against a base git revision, extracts public API items per
//! supported language, and reports removed or changed public symbols along with
//! local references that may be affected.

mod api;
mod deep;
mod refs;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;
use thiserror::Error;

use crate::language::Language;
use crate::output::{OutputFile, render_ledger};
use crate::repo::walk::walk_repository;
use crate::repo::{DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_VISITED_FILES, RepoTrimOptions};

use api::{ApiItem, ApiKind, extract_api};
use refs::{FileRefs, extract_file_refs};

/// Default maximum number of changed files analyzed in one impact run.
pub const DEFAULT_MAX_CHANGED_FILES: usize = 500;
/// Default maximum number of local references recorded per risk.
pub const DEFAULT_MAX_REFERENCES_PER_RISK: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskSeverity {
    High,
    Medium,
    Low,
}

impl RiskSeverity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskKind {
    PublicSymbolRemoved,
    PublicSignatureChanged,
    PublicSymbolKindChanged,
    CssSelectorRemoved,
    EnvVarRemoved,
    DependencyRemoved,
    DependencyVersionChanged,
    SqlSchemaChanged,
    DiagnosticError,
}

impl RiskKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::PublicSymbolRemoved => "public_symbol_removed",
            Self::PublicSignatureChanged => "public_signature_changed",
            Self::PublicSymbolKindChanged => "public_symbol_kind_changed",
            Self::CssSelectorRemoved => "css_selector_removed",
            Self::EnvVarRemoved => "env_var_removed",
            Self::DependencyRemoved => "dependency_removed",
            Self::DependencyVersionChanged => "dependency_version_changed",
            Self::SqlSchemaChanged => "sql_schema_changed",
            Self::DiagnosticError => "diagnostic_error",
        }
    }
}

/// How a risk was established.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskEvidence {
    /// Tree-sitter / manifest / pattern based heuristic.
    Heuristic,
    /// Confirmed by an opt-in language toolchain diagnostic.
    Confirmed,
}

impl RiskEvidence {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Heuristic => "heuristic",
            Self::Confirmed => "confirmed",
        }
    }
}

/// One local reference that mentions a potentially affected symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reference {
    pub path: String,
    pub line: usize,
    pub snippet: String,
}

/// One potential breaking change found in the working tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Risk {
    pub kind: RiskKind,
    pub severity: RiskSeverity,
    pub evidence: RiskEvidence,
    pub path: String,
    pub symbol: String,
    pub symbol_kind: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    pub references: Vec<Reference>,
}

/// Severity breakdown and affected-test summary for quick scanning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImpactSummary {
    pub total: usize,
    pub high: usize,
    pub medium: usize,
    pub low: usize,
    pub affected_files: usize,
    pub affected_tests: usize,
}

/// One opt-in toolchain check attempted during deep analysis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolRun {
    pub tool: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Result of an impact analysis pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImpactReport {
    pub risks: Vec<Risk>,
    pub summary: ImpactSummary,
    pub affected_tests: Vec<String>,
    pub checked_files: usize,
    pub changed_files: usize,
    pub warnings: Vec<String>,
    pub deep_tool_runs: Vec<ToolRun>,
}

impl ImpactReport {
    /// Highest severity present in the report, if any.
    pub fn highest_severity(&self) -> Option<&RiskSeverity> {
        if self.summary.high > 0 {
            Some(&RiskSeverity::High)
        } else if self.summary.medium > 0 {
            Some(&RiskSeverity::Medium)
        } else if self.summary.low > 0 {
            Some(&RiskSeverity::Low)
        } else {
            None
        }
    }

    /// Render the impact report as a Markdown section suitable for appending to
    /// a repotrim bundle.
    pub fn to_markdown(&self) -> String {
        let mut output = String::from("## Potential breaking changes\n\n");
        if self.risks.is_empty() {
            output.push_str("No potential breaking changes detected.\n");
            if !self.affected_tests.is_empty() {
                output.push_str("\n**Affected tests**\n\n");
                for test in &self.affected_tests {
                    output.push_str(&format!("- `{test}`\n"));
                }
            }
            append_deep_tool_runs(&mut output, &self.deep_tool_runs);
            return output;
        }
        let plural = if self.risks.len() == 1 { "" } else { "s" };
        output.push_str(&format!(
            "Found {} potential breaking change{} ({} high, {} medium, {} low) in {} changed file{} — {} affected file{}.\n",
            self.risks.len(),
            plural,
            self.summary.high,
            self.summary.medium,
            self.summary.low,
            self.checked_files,
            if self.checked_files == 1 { "" } else { "s" },
            self.summary.affected_files,
            if self.summary.affected_files == 1 { "" } else { "s" },
        ));
        for risk in &self.risks {
            output.push_str(&format!(
                "\n### {} · {} · `{}` in `{}`\n\n{}\n",
                risk.severity.as_str(),
                risk.evidence.as_str(),
                risk.symbol,
                risk.path,
                risk.message
            ));
            if let Some(before) = &risk.before {
                output.push_str("\n**Before**\n\n");
                output.push_str(&fenced_block(before, fence_language_for_path(&risk.path)));
            }
            if let Some(after) = &risk.after {
                output.push_str("\n**After**\n\n");
                output.push_str(&fenced_block(after, fence_language_for_path(&risk.path)));
            }
            if !risk.references.is_empty() {
                output.push_str("\n**Potential references**\n\n");
                for reference in &risk.references {
                    output.push_str(&format!(
                        "- `{}:{}` — `{}`\n",
                        reference.path, reference.line, reference.snippet
                    ));
                }
            }
        }
        if !self.affected_tests.is_empty() {
            output.push_str("\n**Affected tests**\n\n");
            for test in &self.affected_tests {
                output.push_str(&format!("- `{test}`\n"));
            }
        }
        append_deep_tool_runs(&mut output, &self.deep_tool_runs);
        output
    }

    /// Render the impact report as pretty JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("impact report serialization cannot fail")
    }
}

/// Options controlling impact analysis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactOptions {
    /// Git revision to compare the working tree against. Defaults to `HEAD`.
    pub base_rev: String,
    /// Maximum number of changed files to analyze.
    pub max_changed_files: usize,
    /// Maximum number of references recorded per risk.
    pub max_references_per_risk: usize,
    /// Maximum bytes read from each changed file.
    pub max_file_bytes: usize,
    /// Maximum files visited while building the local reference index.
    pub max_visited_files: usize,
    /// Opt-in deep semantic checks using local language toolchains.
    pub deep: bool,
    /// Explicit permission required before deep mode spawns local toolchains.
    pub allow_toolchain: bool,
    /// Timeout in seconds for each toolchain command.
    pub tool_timeout_secs: u64,
}

impl Default for ImpactOptions {
    fn default() -> Self {
        Self {
            base_rev: "HEAD".to_string(),
            max_changed_files: DEFAULT_MAX_CHANGED_FILES,
            max_references_per_risk: DEFAULT_MAX_REFERENCES_PER_RISK,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_visited_files: DEFAULT_MAX_VISITED_FILES,
            deep: false,
            allow_toolchain: false,
            tool_timeout_secs: 60,
        }
    }
}

/// Errors returned by [`analyze_repository_impact`].
#[derive(Debug, Error)]
pub enum ImpactError {
    #[error("repository root is not a readable directory: {0}")]
    InvalidRoot(PathBuf),
    #[error("git command failed: {command}: {message}")]
    Git { command: String, message: String },
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Analyze code changes in a local repository working tree for potential
/// breaking changes to public APIs, including local reference sites.
pub fn analyze_repository_impact(
    repo_root: &Path,
    options: &ImpactOptions,
) -> Result<ImpactReport, ImpactError> {
    let root = fs::canonicalize(repo_root)
        .map_err(|_| ImpactError::InvalidRoot(repo_root.to_path_buf()))?;
    if !root.is_dir() {
        return Err(ImpactError::InvalidRoot(repo_root.to_path_buf()));
    }

    let base_rev = if options.base_rev.trim().is_empty() {
        "HEAD".to_string()
    } else {
        options.base_rev.trim().to_string()
    };
    run_git(
        &root,
        &["rev-parse", "--verify", &format!("{base_rev}^{{commit}}")],
    )?;

    let mut warnings = Vec::new();
    let mut changes = collect_changes(&root, &base_rev, options, &mut warnings)?;
    changes.sort_by(|a, b| {
        let a_path = a
            .new_path
            .as_deref()
            .or(a.old_path.as_deref())
            .unwrap_or("");
        let b_path = b
            .new_path
            .as_deref()
            .or(b.old_path.as_deref())
            .unwrap_or("");
        a_path.cmp(b_path)
    });

    let reference_index = ReferenceIndex::new(collect_reference_files(&root, options));
    let mut risks = Vec::new();
    for change in &changes {
        analyze_change(change, &reference_index, options, &mut risks);
    }
    let mut deep_tool_runs = Vec::new();
    if options.deep {
        if options.allow_toolchain {
            let deep_risks =
                deep::run_deep_checks(&root, &changes, options, &mut deep_tool_runs, &mut warnings);
            risks.extend(deep_risks);
        } else {
            warnings.push(
                "deep impact analysis requested but --allow-toolchain was not set; skipping toolchains"
                    .to_string(),
            );
        }
    }
    risks.sort_by(|a, b| {
        (
            severity_rank(&a.severity),
            a.path.as_str(),
            a.symbol.as_str(),
            a.message.as_str(),
        )
            .cmp(&(
                severity_rank(&b.severity),
                b.path.as_str(),
                b.symbol.as_str(),
                b.message.as_str(),
            ))
    });

    let affected_tests = compute_affected_tests(&risks, &changes, &reference_index);
    let high = risks
        .iter()
        .filter(|risk| risk.severity == RiskSeverity::High)
        .count();
    let medium = risks
        .iter()
        .filter(|risk| risk.severity == RiskSeverity::Medium)
        .count();
    let low = risks
        .iter()
        .filter(|risk| risk.severity == RiskSeverity::Low)
        .count();
    let mut affected_files = std::collections::BTreeSet::new();
    for risk in &risks {
        affected_files.insert(risk.path.clone());
        for reference in &risk.references {
            affected_files.insert(reference.path.clone());
        }
    }
    let summary = ImpactSummary {
        total: risks.len(),
        high,
        medium,
        low,
        affected_files: affected_files.len(),
        affected_tests: affected_tests.len(),
    };

    Ok(ImpactReport {
        risks,
        summary,
        affected_tests,
        checked_files: changes.len(),
        changed_files: changes.len(),
        warnings,
        deep_tool_runs,
    })
}

/// Render a token ledger with an embedded `impact` field.
pub fn render_ledger_with_impact(files: &[OutputFile], report: &ImpactReport) -> String {
    let mut ledger: serde_json::Value =
        serde_json::from_str(&render_ledger(files)).expect("ledger is valid JSON");
    if let Some(object) = ledger.as_object_mut() {
        object.insert(
            "impact".to_string(),
            serde_json::to_value(report).expect("impact report is serializable"),
        );
    }
    serde_json::to_string_pretty(&ledger).expect("ledger serialization cannot fail")
}

fn append_deep_tool_runs(output: &mut String, runs: &[ToolRun]) {
    if runs.is_empty() {
        return;
    }
    output.push_str("\n**Deep checks**\n\n");
    for run in runs {
        match &run.message {
            Some(message) => output.push_str(&format!(
                "- `{}` — {} — {}\n",
                run.tool, run.status, message
            )),
            None => output.push_str(&format!("- `{}` — {}\n", run.tool, run.status)),
        }
    }
}

fn severity_rank(severity: &RiskSeverity) -> u8 {
    match severity {
        RiskSeverity::High => 0,
        RiskSeverity::Medium => 1,
        RiskSeverity::Low => 2,
    }
}

#[derive(Debug, Clone)]
struct Change {
    old_path: Option<String>,
    new_path: Option<String>,
    old_content: Option<String>,
    new_content: Option<String>,
}

fn collect_changes(
    root: &Path,
    base_rev: &str,
    options: &ImpactOptions,
    warnings: &mut Vec<String>,
) -> Result<Vec<Change>, ImpactError> {
    let mut changes = Vec::new();
    let diff = run_git(
        root,
        &[
            "diff",
            "--name-status",
            "--no-renames",
            "-z",
            base_rev,
            "--",
        ],
    )?;
    let fields: Vec<String> = diff
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .map(|field| String::from_utf8_lossy(field).to_string())
        .collect();
    for pair in fields.chunks(2) {
        if pair.len() != 2 {
            continue;
        }
        let status = pair[0].trim();
        let path = pair[1].clone();
        if changes.len() >= options.max_changed_files {
            warnings.push(format!(
                "changed-file cap ({}) reached; remaining files were not analyzed",
                options.max_changed_files
            ));
            break;
        }
        let old_path = if status.starts_with('A') {
            None
        } else {
            Some(path.clone())
        };
        let new_path = if status.starts_with('D') {
            None
        } else {
            Some(path.clone())
        };
        let old_content = match &old_path {
            Some(path) => read_git_blob(root, base_rev, path, options, warnings)?,
            None => None,
        };
        let new_content = match &new_path {
            Some(path) => read_worktree_file(root, path, options, warnings),
            None => None,
        };
        changes.push(Change {
            old_path,
            new_path,
            old_content,
            new_content,
        });
    }

    let untracked = run_git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for raw in untracked.split(|byte| *byte == 0).filter(|f| !f.is_empty()) {
        if changes.len() >= options.max_changed_files {
            warnings.push(format!(
                "changed-file cap ({}) reached; remaining files were not analyzed",
                options.max_changed_files
            ));
            break;
        }
        let path = String::from_utf8_lossy(raw).to_string();
        let new_content = read_worktree_file(root, &path, options, warnings);
        changes.push(Change {
            old_path: None,
            new_path: Some(path),
            old_content: None,
            new_content,
        });
    }
    Ok(changes)
}

fn read_git_blob(
    root: &Path,
    base_rev: &str,
    path: &str,
    options: &ImpactOptions,
    warnings: &mut Vec<String>,
) -> Result<Option<String>, ImpactError> {
    let spec = format!("{base_rev}:{path}");
    match run_git(root, &["show", &spec]) {
        Ok(bytes) => {
            if bytes.len() > options.max_file_bytes {
                warnings.push(format!("{path}: previous file exceeded max_file_bytes"));
                return Ok(None);
            }
            if bytes.iter().take(8192).any(|byte| *byte == 0) {
                return Ok(None);
            }
            Ok(String::from_utf8(bytes).ok())
        }
        Err(error) => {
            warnings.push(format!("cannot read previous {path}: {error}"));
            Ok(None)
        }
    }
}

fn read_worktree_file(
    root: &Path,
    path: &str,
    options: &ImpactOptions,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let full = root.join(path);
    let metadata = match fs::metadata(&full) {
        Ok(metadata) => metadata,
        Err(error) => {
            warnings.push(format!("cannot stat {path}: {error}"));
            return None;
        }
    };
    if metadata.len() > options.max_file_bytes as u64 {
        warnings.push(format!("{path}: file exceeded max_file_bytes"));
        return None;
    }
    let bytes = match fs::read(&full) {
        Ok(bytes) => bytes,
        Err(error) => {
            warnings.push(format!("cannot read {path}: {error}"));
            return None;
        }
    };
    if bytes.iter().take(8192).any(|byte| *byte == 0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn collect_reference_files(root: &Path, options: &ImpactOptions) -> Vec<(String, String)> {
    let trim_options = RepoTrimOptions {
        max_visited_files: options.max_visited_files,
        max_file_bytes: options.max_file_bytes,
        ..Default::default()
    };
    match walk_repository(root, &trim_options) {
        Ok(walked) => walked
            .files
            .into_iter()
            .map(|file| (file.rel_path, file.content))
            .collect(),
        Err(_) => Vec::new(),
    }
}

struct ReferenceIndex {
    files: Vec<(String, String)>,
    cache: RefCell<HashMap<String, Option<FileRefs>>>,
}

impl ReferenceIndex {
    fn new(files: Vec<(String, String)>) -> Self {
        Self {
            files,
            cache: RefCell::new(HashMap::new()),
        }
    }

    fn files(&self) -> &[(String, String)] {
        &self.files
    }

    fn file_refs(&self, path: &str, content: &str) -> Option<FileRefs> {
        if let Some(cached) = self.cache.borrow().get(path).cloned() {
            return cached;
        }
        let parsed = extract_file_refs(Path::new(path), content);
        self.cache
            .borrow_mut()
            .insert(path.to_string(), parsed.clone());
        parsed
    }

    fn find_references(
        &self,
        symbol: &str,
        symbol_kind: &str,
        skip_path: Option<&str>,
        max: usize,
    ) -> Vec<Reference> {
        if max == 0 {
            return Vec::new();
        }
        let token = base_token(symbol);
        if token.is_empty() {
            return Vec::new();
        }
        let use_ast = !matches!(
            symbol_kind,
            "environment variable" | "selector" | "sql" | "dependency"
        );
        let mut alias_targets: BTreeSet<String> = BTreeSet::new();
        alias_targets.insert(token.clone());
        let mut queue = vec![token.clone()];
        while let Some(current) = queue.pop() {
            for (path, content) in &self.files {
                let Some(refs) = self.file_refs(path, content) else {
                    continue;
                };
                if let Some(aliases) = refs.aliases.get(&current) {
                    for alias in aliases {
                        if alias_targets.insert(alias.clone()) {
                            queue.push(alias.clone());
                        }
                    }
                }
            }
        }
        let mut references = Vec::new();
        let mut seen: BTreeSet<(String, usize)> = BTreeSet::new();
        for (path, content) in &self.files {
            if skip_path.is_some_and(|skip| skip == path) {
                continue;
            }
            if use_ast && let Some(refs) = self.file_refs(path, content) {
                let targets = &alias_targets;
                for occurrence in &refs.occurrences {
                    if targets.contains(&occurrence.token)
                        && seen.insert((path.clone(), occurrence.line))
                    {
                        references.push(Reference {
                            path: path.clone(),
                            line: occurrence.line,
                            snippet: occurrence.snippet.clone(),
                        });
                        if references.len() >= max {
                            return references;
                        }
                    }
                }
            } else {
                for (index, line) in content.lines().enumerate() {
                    if contains_identifier(line, &token) && seen.insert((path.clone(), index + 1)) {
                        references.push(Reference {
                            path: path.clone(),
                            line: index + 1,
                            snippet: clip_snippet(line.trim()),
                        });
                        if references.len() >= max {
                            return references;
                        }
                    }
                }
            }
        }
        references
    }
}

fn analyze_change(
    change: &Change,
    index: &ReferenceIndex,
    options: &ImpactOptions,
    risks: &mut Vec<Risk>,
) {
    let display_path = change
        .new_path
        .as_deref()
        .or(change.old_path.as_deref())
        .unwrap_or("");
    analyze_manifest_change(change, display_path, risks);
    analyze_env_var_change(change, display_path, index, options, risks);
    analyze_sql_change(change, display_path, risks);

    let language_path = change
        .new_path
        .as_deref()
        .or(change.old_path.as_deref())
        .map(Path::new);
    let Some(path) = language_path else {
        return;
    };
    if Language::detect(path).is_none() {
        return;
    }
    let old_items: Vec<ApiItem> = match (&change.old_path, &change.old_content) {
        (Some(old_path), Some(content)) => extract_api(Path::new(old_path), content),
        _ => Vec::new(),
    };
    let new_items: Vec<ApiItem> = match (&change.new_path, &change.new_content) {
        (Some(new_path), Some(content)) => extract_api(Path::new(new_path), content),
        _ => Vec::new(),
    };
    let mut old_groups: BTreeMap<&str, Vec<&ApiItem>> = BTreeMap::new();
    for item in &old_items {
        old_groups.entry(item.name.as_str()).or_default().push(item);
    }
    let mut new_groups: BTreeMap<&str, Vec<&ApiItem>> = BTreeMap::new();
    for item in &new_items {
        new_groups.entry(item.name.as_str()).or_default().push(item);
    }

    for (name, olds) in old_groups {
        let news = new_groups.get(name).cloned().unwrap_or_default();
        let mut used = vec![false; news.len()];
        let mut unmatched_old = Vec::new();
        for old in olds {
            if let Some(pos) = news.iter().enumerate().position(|(i, candidate)| {
                !used[i] && candidate.kind == old.kind && candidate.signature == old.signature
            }) {
                used[pos] = true;
            } else {
                unmatched_old.push(old);
            }
        }
        for old in unmatched_old {
            let same_kind = news
                .iter()
                .enumerate()
                .find(|(i, candidate)| !used[*i] && candidate.kind == old.kind)
                .map(|(i, _)| i);
            let any_kind = news
                .iter()
                .enumerate()
                .find(|(i, _)| !used[*i])
                .map(|(i, _)| i);
            if let Some(pos) = same_kind {
                used[pos] = true;
                let new = news[pos];
                let severity = match old.kind {
                    ApiKind::Type
                    | ApiKind::Function
                    | ApiKind::Method
                    | ApiKind::Property
                    | ApiKind::Reexport => RiskSeverity::High,
                    ApiKind::Constant | ApiKind::Selector => RiskSeverity::Medium,
                };
                let references = index.find_references(
                    &old.name,
                    old.kind.as_str(),
                    Some(display_path),
                    options.max_references_per_risk,
                );
                risks.push(Risk {
                    kind: RiskKind::PublicSignatureChanged,
                    severity,
                    evidence: RiskEvidence::Heuristic,
                    path: display_path.to_string(),
                    symbol: old.name.clone(),
                    symbol_kind: old.kind.as_str().to_string(),
                    message: format!(
                        "Public {} `{}` changed signature in `{}`.",
                        old.kind.as_str(),
                        old.name,
                        display_path
                    ),
                    before: Some(old.signature.clone()),
                    after: Some(new.signature.clone()),
                    references,
                });
            } else if let Some(pos) = any_kind {
                used[pos] = true;
                let new = news[pos];
                let references = index.find_references(
                    &old.name,
                    old.kind.as_str(),
                    Some(display_path),
                    options.max_references_per_risk,
                );
                risks.push(Risk {
                    kind: RiskKind::PublicSymbolKindChanged,
                    severity: RiskSeverity::High,
                    evidence: RiskEvidence::Heuristic,
                    path: display_path.to_string(),
                    symbol: old.name.clone(),
                    symbol_kind: old.kind.as_str().to_string(),
                    message: format!(
                        "Public API `{}` changed kind from {} to {} in `{}`.",
                        old.name,
                        old.kind.as_str(),
                        new.kind.as_str(),
                        display_path
                    ),
                    before: Some(old.signature.clone()),
                    after: Some(new.signature.clone()),
                    references,
                });
            } else {
                let is_selector = old.kind == ApiKind::Selector;
                let severity = if is_selector {
                    RiskSeverity::Medium
                } else {
                    RiskSeverity::High
                };
                let kind = if is_selector {
                    RiskKind::CssSelectorRemoved
                } else {
                    RiskKind::PublicSymbolRemoved
                };
                let references = index.find_references(
                    &old.name,
                    old.kind.as_str(),
                    Some(display_path),
                    options.max_references_per_risk,
                );
                risks.push(Risk {
                    kind,
                    severity,
                    evidence: RiskEvidence::Heuristic,
                    path: display_path.to_string(),
                    symbol: old.name.clone(),
                    symbol_kind: old.kind.as_str().to_string(),
                    message: format!(
                        "Removed public {} `{}` from `{}`.",
                        old.kind.as_str(),
                        old.name,
                        display_path
                    ),
                    before: Some(old.signature.clone()),
                    after: None,
                    references,
                });
            }
        }
    }
}

fn contains_identifier(line: &str, token: &str) -> bool {
    let bytes = line.as_bytes();
    let token_bytes = token.as_bytes();
    if token_bytes.is_empty() || token_bytes.len() > bytes.len() {
        return false;
    }
    let is_ident = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let mut start = 0usize;
    while start + token_bytes.len() <= bytes.len() {
        if &bytes[start..start + token_bytes.len()] == token_bytes {
            let before_ok = start == 0 || !is_ident(bytes[start - 1]);
            let after_pos = start + token_bytes.len();
            let after_ok = after_pos == bytes.len() || !is_ident(bytes[after_pos]);
            if before_ok && after_ok {
                return true;
            }
        }
        start += 1;
    }
    false
}

fn compute_affected_tests(
    risks: &[Risk],
    changes: &[Change],
    index: &ReferenceIndex,
) -> Vec<String> {
    let files = index.files();
    if risks.is_empty() {
        return Vec::new();
    }
    let tokens: BTreeSet<String> = risks
        .iter()
        .map(|risk| base_token(&risk.symbol))
        .filter(|token| !token.is_empty())
        .collect();
    let generic_stems = ["main", "lib", "index", "mod", "app", "server"];
    let changed_stems: BTreeSet<String> = changes
        .iter()
        .filter_map(|change| change.new_path.as_deref().or(change.old_path.as_deref()))
        .filter_map(|path| Path::new(path).file_stem().and_then(|s| s.to_str()))
        .map(|stem| stem.to_ascii_lowercase())
        .filter(|stem| stem.len() >= 3 && !generic_stems.contains(&stem.as_str()))
        .collect();
    let mut tests = BTreeSet::new();
    for (path, content) in files {
        if !is_test_path(path) {
            continue;
        }
        let lower_path = path.to_ascii_lowercase();
        let base_matches = changed_stems
            .iter()
            .any(|stem| lower_path.contains(stem.as_str()));
        let symbol_matches = tokens
            .iter()
            .any(|token| contains_identifier(content, token));
        if base_matches || symbol_matches {
            tests.insert(path.clone());
        }
    }
    tests.into_iter().collect()
}

fn is_test_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    let components: Vec<&str> = normalized.split('/').collect();
    let name = components.last().copied().unwrap_or("");
    let test_dirs = [
        "test",
        "tests",
        "__tests__",
        "fixtures",
        "snapshots",
        "__snapshots__",
    ];
    if components
        .iter()
        .take(components.len().saturating_sub(1))
        .any(|component| test_dirs.contains(component))
    {
        return true;
    }
    name.contains(".test.")
        || name.contains(".spec.")
        || name.ends_with("_test.go")
        || name.ends_with("_test.rs")
        || name.ends_with("_test.py")
        || name.starts_with("test_")
        || name.ends_with("test.java")
        || name.ends_with("tests.cs")
        || name.ends_with("test.cs")
}

fn base_token(symbol: &str) -> String {
    symbol
        .trim_start_matches(['.', '#'])
        .rsplit(['.', ':'])
        .next()
        .unwrap_or(symbol)
        .trim_start_matches(['.', '#'])
        .to_string()
}

fn analyze_manifest_change(change: &Change, display_path: &str, risks: &mut Vec<Risk>) {
    let Some(old_content) = change.old_content.as_deref() else {
        return;
    };
    let Some(new_content) = change.new_content.as_deref() else {
        return;
    };
    let file_name = Path::new(display_path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !is_manifest_name(&file_name) {
        return;
    }
    let old_deps = extract_dependencies(&file_name, old_content);
    let new_deps = extract_dependencies(&file_name, new_content);
    for (name, old_value) in old_deps {
        match new_deps.get(&name) {
            None => {
                risks.push(Risk {
                    kind: RiskKind::DependencyRemoved,
                    severity: RiskSeverity::High,
                    evidence: RiskEvidence::Heuristic,
                    path: display_path.to_string(),
                    symbol: name.clone(),
                    symbol_kind: "dependency".to_string(),
                    message: format!("Removed dependency `{}` from `{}`.", name, display_path),
                    before: Some(old_value),
                    after: None,
                    references: Vec::new(),
                });
            }
            Some(new_value) if new_value != &old_value => {
                risks.push(Risk {
                    kind: RiskKind::DependencyVersionChanged,
                    severity: RiskSeverity::Medium,
                    evidence: RiskEvidence::Heuristic,
                    path: display_path.to_string(),
                    symbol: name.clone(),
                    symbol_kind: "dependency".to_string(),
                    message: format!(
                        "Dependency `{}` changed version in `{}`.",
                        name, display_path
                    ),
                    before: Some(old_value),
                    after: Some(new_value.clone()),
                    references: Vec::new(),
                });
            }
            _ => {}
        }
    }
}

fn is_manifest_name(file_name: &str) -> bool {
    matches!(
        file_name,
        "package.json"
            | "cargo.toml"
            | "go.mod"
            | "pyproject.toml"
            | "pipfile"
            | "pom.xml"
            | "build.gradle"
            | "build.gradle.kts"
            | "setup.cfg"
    ) || (file_name.starts_with("requirements") && file_name.ends_with(".txt"))
}

fn extract_dependencies(file_name: &str, content: &str) -> BTreeMap<String, String> {
    match file_name {
        "package.json" => extract_package_json_dependencies(content),
        "cargo.toml" => extract_toml_dependencies(content, TomlKind::Cargo),
        "pyproject.toml" => extract_toml_dependencies(content, TomlKind::Pyproject),
        "pipfile" => extract_toml_dependencies(content, TomlKind::Pipfile),
        "pom.xml" => extract_pom_dependencies(content),
        "build.gradle" | "build.gradle.kts" => extract_gradle_dependencies(content),
        "go.mod" => extract_gomod_dependencies(content),
        "setup.cfg" => extract_setup_cfg_dependencies(content),
        _ if file_name.starts_with("requirements") => extract_requirements_dependencies(content),
        _ => BTreeMap::new(),
    }
}

fn extract_package_json_dependencies(content: &str) -> BTreeMap<String, String> {
    let mut deps = BTreeMap::new();
    let Ok(value) = serde_json::from_str::<serde_json::Value>(content) else {
        return deps;
    };
    for section in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        if let Some(map) = value.get(section).and_then(|value| value.as_object()) {
            for (name, version) in map {
                let version = version
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| version.to_string());
                deps.insert(name.clone(), format!("{section}: {version}"));
            }
        }
    }
    deps
}

enum TomlKind {
    Cargo,
    Pyproject,
    Pipfile,
}

fn extract_toml_dependencies(content: &str, kind: TomlKind) -> BTreeMap<String, String> {
    let mut deps = BTreeMap::new();
    let Ok(table) = toml::from_str::<toml::Table>(content) else {
        return deps;
    };
    let value = toml::Value::Table(table);
    match kind {
        TomlKind::Cargo => {
            for section in [
                "dependencies",
                "dev-dependencies",
                "build-dependencies",
                "workspace.dependencies",
            ] {
                if let Some(table) = value
                    .get("workspace")
                    .and_then(|workspace| workspace.get("dependencies"))
                    .and_then(toml::Value::as_table)
                    .filter(|_| section == "workspace.dependencies")
                {
                    for (name, version) in table {
                        deps.insert(name.clone(), format!("workspace: {version}"));
                    }
                }
                let path: Vec<&str> = section.split('.').collect();
                let mut current = &value;
                let mut found = true;
                for part in &path {
                    match current.get(*part) {
                        Some(next) => current = next,
                        None => {
                            found = false;
                            break;
                        }
                    }
                }
                if found && let Some(table) = current.as_table() {
                    for (name, version) in table {
                        deps.insert(name.clone(), format!("{section}: {version}"));
                    }
                }
            }
        }
        TomlKind::Pyproject => {
            if let Some(items) = value
                .get("project")
                .and_then(|project| project.get("dependencies"))
                .and_then(toml::Value::as_array)
            {
                for item in items {
                    if let Some(spec) = item.as_str() {
                        insert_requirement(&mut deps, spec);
                    }
                }
            }
            if let Some(optional) = value
                .get("project")
                .and_then(|project| project.get("optional-dependencies"))
                .and_then(toml::Value::as_table)
            {
                for (group, items) in optional {
                    if let Some(items) = items.as_array() {
                        for item in items {
                            if let Some(spec) = item.as_str() {
                                let mut group_deps = BTreeMap::new();
                                insert_requirement(&mut group_deps, spec);
                                for (name, version) in group_deps {
                                    deps.insert(name, format!("optional.{group}: {version}"));
                                }
                            }
                        }
                    }
                }
            }
            if let Some(poetry) = value
                .get("tool")
                .and_then(|tool| tool.get("poetry"))
                .and_then(|poetry| poetry.get("dependencies"))
                .and_then(toml::Value::as_table)
            {
                for (name, version) in poetry {
                    if name != "python" {
                        deps.insert(name.clone(), format!("poetry: {version}"));
                    }
                }
            }
        }
        TomlKind::Pipfile => {
            for section in ["packages", "dev-packages"] {
                if let Some(table) = value.get(section).and_then(toml::Value::as_table) {
                    for (name, version) in table {
                        deps.insert(name.clone(), format!("{section}: {version}"));
                    }
                }
            }
        }
    }
    deps
}

fn extract_pom_dependencies(content: &str) -> BTreeMap<String, String> {
    use quick_xml::events::Event;
    let mut deps = BTreeMap::new();
    let mut reader = quick_xml::Reader::from_str(content);
    let mut in_dependency = false;
    let mut current_tag = String::new();
    let mut group_id = String::new();
    let mut artifact_id = String::new();
    let mut version = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) => {
                let name = event.name().as_ref().to_string();
                if name == "dependency" {
                    in_dependency = true;
                    group_id.clear();
                    artifact_id.clear();
                    version.clear();
                } else if in_dependency {
                    current_tag = name;
                }
            }
            Ok(Event::Text(event)) if in_dependency && !current_tag.is_empty() => {
                let text = event
                    .xml_content(quick_xml::XmlVersion::default())
                    .trim()
                    .to_string();
                match current_tag.as_str() {
                    "groupId" => group_id = text,
                    "artifactId" => artifact_id = text,
                    "version" => version = text,
                    _ => {}
                }
            }
            Ok(Event::End(event)) => {
                let name = event.name().as_ref().to_string();
                if name == "dependency" {
                    if !artifact_id.is_empty() {
                        deps.insert(artifact_id.clone(), format!("{}:{}", group_id, version));
                    }
                    in_dependency = false;
                    current_tag.clear();
                } else if name == current_tag {
                    current_tag.clear();
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    deps
}

fn extract_gradle_dependencies(content: &str) -> BTreeMap<String, String> {
    let mut deps = BTreeMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with('*') || trimmed.is_empty() {
            continue;
        }
        for item in quoted_items(trimmed) {
            let parts: Vec<&str> = item.split(':').collect();
            if parts.len() >= 2 {
                let artifact = parts[1].trim();
                if !artifact.is_empty() {
                    deps.insert(artifact.to_string(), item);
                }
            }
        }
    }
    deps
}

fn extract_gomod_dependencies(content: &str) -> BTreeMap<String, String> {
    let mut deps = BTreeMap::new();
    let mut in_require = false;
    for line in content.lines() {
        let trimmed = line.split("//").next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("require (") {
            in_require = true;
            continue;
        }
        if in_require && trimmed == ")" {
            in_require = false;
            continue;
        }
        let entry = if let Some(rest) = trimmed.strip_prefix("require ") {
            if rest.trim_start().starts_with('(') {
                in_require = true;
                continue;
            }
            rest.trim()
        } else if in_require {
            trimmed
        } else {
            continue;
        };
        let parts: Vec<&str> = entry.split_whitespace().collect();
        if parts.len() >= 2 {
            deps.insert(parts[0].to_string(), parts[1].to_string());
        }
    }
    deps
}

fn extract_setup_cfg_dependencies(content: &str) -> BTreeMap<String, String> {
    let mut deps = BTreeMap::new();
    let mut in_install_requires = false;
    for line in content.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with('[') {
            in_install_requires = false;
            continue;
        }
        if lower.starts_with("install_requires") {
            in_install_requires = !trimmed.contains(']');
            if let Some((_, rest)) = trimmed.split_once('=') {
                for spec in rest.split(',') {
                    insert_requirement(&mut deps, spec.trim());
                }
            }
            continue;
        }
        if in_install_requires {
            for spec in trimmed.split(',') {
                insert_requirement(&mut deps, spec.trim());
            }
        }
    }
    deps
}

fn extract_requirements_dependencies(content: &str) -> BTreeMap<String, String> {
    let mut deps = BTreeMap::new();
    for line in content.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() || trimmed.starts_with('-') {
            continue;
        }
        insert_requirement(&mut deps, trimmed);
    }
    deps
}

fn quoted_items(line: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if ch == '"' || ch == '\'' {
            let quote = ch;
            let mut value = String::new();
            for next in chars.by_ref() {
                if next == quote {
                    break;
                }
                value.push(next);
            }
            if !value.is_empty() {
                items.push(value);
            }
        }
    }
    items
}

fn insert_requirement(deps: &mut BTreeMap<String, String>, spec: &str) {
    let spec = spec.trim();
    if spec.is_empty() {
        return;
    }
    let split_at = spec
        .find(['=', '<', '>', '~', '!', '[', ' '])
        .unwrap_or(spec.len());
    let name = spec[..split_at].trim().to_ascii_lowercase();
    let version = spec[split_at..].trim();
    if !name.is_empty() {
        deps.insert(
            name,
            if version.is_empty() {
                "*".to_string()
            } else {
                version.to_string()
            },
        );
    }
}

fn analyze_env_var_change(
    change: &Change,
    display_path: &str,
    index: &ReferenceIndex,
    options: &ImpactOptions,
    risks: &mut Vec<Risk>,
) {
    let old_content = change.old_content.as_deref().unwrap_or("");
    let new_content = change.new_content.as_deref().unwrap_or("");
    if old_content == new_content {
        return;
    }
    let language_path = change
        .new_path
        .as_deref()
        .or(change.old_path.as_deref())
        .map(Path::new);
    let old_vars = extract_env_vars(language_path, old_content);
    let new_vars = extract_env_vars(language_path, new_content);
    for var in old_vars.difference(&new_vars) {
        let references = index.find_references(
            var,
            "environment variable",
            Some(display_path),
            options.max_references_per_risk,
        );
        risks.push(Risk {
            kind: RiskKind::EnvVarRemoved,
            severity: RiskSeverity::Medium,
            evidence: RiskEvidence::Heuristic,
            path: display_path.to_string(),
            symbol: var.clone(),
            symbol_kind: "environment variable".to_string(),
            message: format!(
                "Removed environment variable `{}` used in `{}`.",
                var, display_path
            ),
            before: None,
            after: None,
            references,
        });
    }
}

fn extract_env_vars(path: Option<&Path>, source: &str) -> BTreeSet<String> {
    let mut vars = BTreeSet::new();
    let language = path.and_then(Language::detect);
    if let Some(language) = language
        && let Some(grammar) = refs::language_grammar(language)
        && let Some(tree) = parse_tree(grammar, source)
    {
        collect_env_vars_from_ast(tree.root_node(), source, &mut vars);
        return vars;
    }
    extract_env_vars_from_text(source, &mut vars);
    vars
}

fn parse_tree(grammar: tree_sitter::Language, source: &str) -> Option<tree_sitter::Tree> {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&grammar).ok()?;
    parser.parse(source, None)
}

fn collect_env_vars_from_ast(node: tree_sitter::Node, source: &str, vars: &mut BTreeSet<String>) {
    let kind = node.kind();
    if kind == "comment" || kind.ends_with("_comment") {
        return;
    }
    let is_expr = kind.contains("expression")
        || matches!(
            kind,
            "attribute"
                | "call"
                | "selector_expression"
                | "invocation_expression"
                | "method_invocation"
                | "field_expression"
                | "macro_invocation"
        );
    if is_expr && let Some(text) = source.get(node.byte_range()) {
        extract_env_vars_from_text(text, vars);
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_env_vars_from_ast(child, source, vars);
    }
}

fn extract_env_vars_from_text(source: &str, vars: &mut BTreeSet<String>) {
    const PATTERNS: &[(&str, bool)] = &[
        ("process.env.", true),
        ("import.meta.env.", true),
        ("os.environ[", false),
        ("os.environ.get(", false),
        ("os.getenv(", false),
        ("std::env::var(", false),
        ("env::var(", false),
        ("os.Getenv(", false),
        ("System.getenv(", false),
        ("Environment.GetEnvironmentVariable(", false),
    ];
    for line in source.lines() {
        for (pattern, bare_identifier) in PATTERNS {
            let mut rest = line;
            while let Some(index) = rest.find(pattern) {
                let after = &rest[index + pattern.len()..];
                let name = if *bare_identifier {
                    let end = after
                        .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                        .unwrap_or(after.len());
                    after[..end].to_string()
                } else {
                    take_quoted(after).unwrap_or_default()
                };
                if !name.is_empty()
                    && name
                        .chars()
                        .next()
                        .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
                    && name
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                {
                    vars.insert(name);
                }
                rest = after;
            }
        }
    }
}

fn take_quoted(input: &str) -> Option<String> {
    let trimmed = input.trim_start();
    let quote = trimmed.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let rest = &trimmed[1..];
    let end = rest.find(quote)?;
    Some(rest[..end].to_string())
}

fn normalize_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_sql_statements(source: &str) -> Option<Vec<String>> {
    use sqlparser::dialect::GenericDialect;
    use sqlparser::parser::Parser as SqlParser;
    let dialect = GenericDialect {};
    let statements = SqlParser::parse_sql(&dialect, source).ok()?;
    Some(
        statements
            .iter()
            .map(|statement| normalize_whitespace(&statement.to_string()).to_ascii_lowercase())
            .collect(),
    )
}

fn analyze_sql_change(change: &Change, display_path: &str, risks: &mut Vec<Risk>) {
    if !display_path.to_ascii_lowercase().ends_with(".sql") {
        return;
    }
    let old_content = change.old_content.as_deref().unwrap_or("");
    let new_content = change.new_content.as_deref().unwrap_or("");
    let old_statements = parse_sql_statements(old_content).unwrap_or_default();
    let old_set: BTreeSet<String> = old_statements.into_iter().collect();
    if let Some(new_statements) = parse_sql_statements(new_content) {
        for statement in new_statements {
            if old_set.contains(&statement) {
                continue;
            }
            let dangerous = statement.starts_with("drop ")
                || statement.starts_with("alter table")
                || statement.starts_with("truncate")
                || statement.starts_with("rename table");
            if dangerous {
                risks.push(Risk {
                    kind: RiskKind::SqlSchemaChanged,
                    severity: RiskSeverity::Medium,
                    evidence: RiskEvidence::Heuristic,
                    path: display_path.to_string(),
                    symbol: clip_snippet(&statement),
                    symbol_kind: "sql".to_string(),
                    message: format!(
                        "New destructive SQL statement in `{}`: {}",
                        display_path,
                        clip_snippet(&statement)
                    ),
                    before: None,
                    after: Some(statement),
                    references: Vec::new(),
                });
            }
        }
        return;
    }
    // Fallback for SQL dialects the parser does not accept.
    let old_lines: BTreeSet<String> = old_content
        .lines()
        .map(|line| normalize_whitespace(line).to_ascii_lowercase())
        .collect();
    for line in new_content.lines() {
        let normalized = normalize_whitespace(line).to_ascii_lowercase();
        if normalized.is_empty() || old_lines.contains(&normalized) {
            continue;
        }
        let dangerous = normalized.contains("drop table")
            || normalized.contains("alter table")
            || normalized.contains("drop column")
            || normalized.contains("rename table")
            || normalized.starts_with("truncate ");
        if dangerous {
            risks.push(Risk {
                kind: RiskKind::SqlSchemaChanged,
                severity: RiskSeverity::Medium,
                evidence: RiskEvidence::Heuristic,
                path: display_path.to_string(),
                symbol: clip_snippet(line.trim()),
                symbol_kind: "sql".to_string(),
                message: format!(
                    "New destructive SQL statement in `{}`: {}",
                    display_path,
                    clip_snippet(line.trim())
                ),
                before: None,
                after: Some(line.trim().to_string()),
                references: Vec::new(),
            });
        }
    }
}

fn clip_snippet(line: &str) -> String {
    const MAX: usize = 120;
    if line.chars().count() <= MAX {
        line.to_string()
    } else {
        let clipped: String = line.chars().take(MAX).collect();
        format!("{clipped}…")
    }
}

fn run_git(root: &Path, args: &[&str]) -> Result<Vec<u8>, ImpactError> {
    let command = format!("git {}", args.join(" "));
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|error| ImpactError::Git {
            command: command.clone(),
            message: error.to_string(),
        })?;
    if !output.status.success() {
        return Err(ImpactError::Git {
            command,
            message: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(output.stdout)
}

fn fence_language_for_path(path: &str) -> &'static str {
    crate::output::fence_language(Path::new(path))
}

fn fenced_block(content: &str, language: &str) -> String {
    let fence = fence_for(content);
    let mut out = String::new();
    out.push_str(&fence);
    out.push_str(language);
    out.push('\n');
    out.push_str(content);
    if !content.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&fence);
    out.push_str("\n\n");
    out
}

fn fence_for(content: &str) -> String {
    let mut longest = 0usize;
    let mut current = 0usize;
    for ch in content.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    "`".repeat(longest.max(2) + 1)
}
