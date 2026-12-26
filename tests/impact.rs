use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use repotrim::{ImpactError, ImpactOptions, RiskKind, RiskSeverity, analyze_repository_impact};

fn temp_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "repotrim-impact-test-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    run_git(&dir, &["init", "-q"]);
    run_git(&dir, &["config", "user.email", "test@example.com"]);
    run_git(&dir, &["config", "user.name", "Test User"]);
    dir
}

fn run_git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn commit_all(dir: &Path, message: &str) {
    run_git(dir, &["add", "-A"]);
    run_git(dir, &["commit", "-qm", message]);
}

#[test]
fn detects_changed_and_removed_exported_symbols_with_references() {
    let dir = temp_repo("ts");
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string): string {\n  return \"Hello, \" + name;\n}\n",
    );
    write(
        &dir,
        "src/main.ts",
        "import { greet } from \"./helper\";\nconsole.log(greet(\"world\"));\n",
    );
    commit_all(&dir, "initial");

    // Change the public signature.
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string, loud: boolean): string {\n  const value = \"Hello, \" + name;\n  return loud ? value.toUpperCase() : value;\n}\n",
    );
    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    assert_eq!(report.changed_files, 1);
    let risk = report
        .risks
        .iter()
        .find(|risk| risk.symbol == "greet")
        .expect("changed signature risk");
    assert_eq!(risk.kind, RiskKind::PublicSignatureChanged);
    assert_eq!(risk.severity, RiskSeverity::High);
    assert_eq!(risk.path, "src/helper.ts");
    assert!(risk.before.as_deref().unwrap().contains("name: string"));
    assert!(risk.after.as_deref().unwrap().contains("loud: boolean"));
    assert!(
        risk.references
            .iter()
            .any(|reference| reference.path == "src/main.ts")
    );
    assert!(report.to_markdown().contains("Potential breaking changes"));
    assert!(report.to_json().contains("public_signature_changed"));

    // Remove the exported symbol entirely.
    write(
        &dir,
        "src/helper.ts",
        "export function farewell(name: string): string {\n  return \"Bye, \" + name;\n}\n",
    );
    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    let removed = report
        .risks
        .iter()
        .find(|risk| risk.symbol == "greet")
        .expect("removed symbol risk");
    assert_eq!(removed.kind, RiskKind::PublicSymbolRemoved);
    assert_eq!(removed.severity, RiskSeverity::High);
    assert!(
        removed
            .references
            .iter()
            .any(|reference| reference.path == "src/main.ts")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deleted_file_flags_removed_symbols_and_uses_base_revision() {
    let dir = temp_repo("deleted");
    write(
        &dir,
        "lib/util.py",
        "def helper(value):\n    return value + 1\n",
    );
    write(
        &dir,
        "app.py",
        "from lib.util import helper\n\nprint(helper(1))\n",
    );
    commit_all(&dir, "initial");
    fs::remove_file(dir.join("lib/util.py")).unwrap();

    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    let removed = report
        .risks
        .iter()
        .find(|risk| risk.symbol == "helper")
        .expect("removed python function risk");
    assert_eq!(removed.kind, RiskKind::PublicSymbolRemoved);
    assert_eq!(removed.path, "lib/util.py");
    assert!(
        removed
            .references
            .iter()
            .any(|reference| reference.path == "app.py")
    );

    // Compare against the previous commit explicitly (the deleted file exists there).
    let options = ImpactOptions {
        base_rev: "HEAD~0".to_string(),
        ..Default::default()
    };
    let same = analyze_repository_impact(&dir, &options).unwrap();
    assert_eq!(same.risks.len(), report.risks.len());

    let bad = analyze_repository_impact(
        &dir,
        &ImpactOptions {
            base_rev: "does-not-exist".to_string(),
            ..Default::default()
        },
    );
    assert!(matches!(bad, Err(ImpactError::Git { .. })));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn added_untracked_files_and_internal_edits_do_not_report_risks() {
    let dir = temp_repo("no-risk");
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string): string {\n  return \"Hello, \" + name;\n}\n",
    );
    write(&dir, "README.md", "# Demo\n");
    commit_all(&dir, "initial");

    // Internal body-only change does not alter the public signature.
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string): string {\n  const trimmed = name.trim();\n  return \"Hello, \" + trimmed;\n}\n",
    );
    // Untracked file has no previous API to break.
    write(&dir, "src/new.ts", "export const added = 1;\n");

    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    assert_eq!(report.changed_files, 2);
    assert!(report.risks.is_empty(), "risks: {:?}", report.risks);
    assert!(
        report
            .to_markdown()
            .contains("No potential breaking changes detected.")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn removed_css_selector_is_reported_with_html_reference() {
    let dir = temp_repo("css");
    write(
        &dir,
        "site.css",
        ".btn { color: red; }\n.card { color: blue; }\n",
    );
    write(&dir, "index.html", "<button class=\"btn\">Go</button>\n");
    commit_all(&dir, "initial");
    write(&dir, "site.css", ".card { color: blue; }\n");

    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    let risk = report
        .risks
        .iter()
        .find(|risk| risk.symbol == ".btn")
        .expect("removed css selector risk");
    assert_eq!(risk.kind, RiskKind::CssSelectorRemoved);
    assert_eq!(risk.severity, RiskSeverity::Medium);
    assert!(
        risk.references
            .iter()
            .any(|reference| reference.path == "index.html")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reports_dependency_env_sql_and_affected_test_signals() {
    let dir = temp_repo("signals");
    write(
        &dir,
        "package.json",
        "{\n  \"dependencies\": {\n    \"express\": \"^4.0.0\",\n    \"left-pad\": \"1.0.0\"\n  }\n}\n",
    );
    write(
        &dir,
        "src/config.ts",
        "export const apiUrl = process.env.API_URL;\nexport const keep = process.env.KEEP_ME;\n",
    );
    write(
        &dir,
        "src/config.test.ts",
        "import { apiUrl } from \"./config\";\nconsole.log(apiUrl);\n",
    );
    write(
        &dir,
        "migrations/001.sql",
        "CREATE TABLE users (id INT, name TEXT);\n",
    );
    commit_all(&dir, "initial");

    write(
        &dir,
        "src/config.ts",
        "export const keep = process.env.KEEP_ME;\n",
    );
    write(
        &dir,
        "package.json",
        "{\n  \"dependencies\": {\n    \"express\": \"^5.0.0\"\n  }\n}\n",
    );
    write(
        &dir,
        "migrations/001.sql",
        "CREATE TABLE users (id INT, name TEXT);\nALTER TABLE users DROP COLUMN name;\n",
    );

    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    let kinds: Vec<&RiskKind> = report.risks.iter().map(|risk| &risk.kind).collect();
    assert!(
        kinds.contains(&&RiskKind::EnvVarRemoved),
        "risks: {report:?}"
    );
    assert!(
        kinds.contains(&&RiskKind::DependencyRemoved),
        "risks: {report:?}"
    );
    assert!(
        kinds.contains(&&RiskKind::DependencyVersionChanged),
        "risks: {report:?}"
    );
    assert!(
        kinds.contains(&&RiskKind::SqlSchemaChanged),
        "risks: {report:?}"
    );
    assert!(
        report
            .risks
            .iter()
            .any(|risk| risk.kind == RiskKind::EnvVarRemoved && risk.symbol == "API_URL")
    );
    assert!(
        report
            .risks
            .iter()
            .any(|risk| risk.kind == RiskKind::DependencyRemoved && risk.symbol == "left-pad")
    );
    assert!(
        report
            .risks
            .iter()
            .any(|risk| risk.kind == RiskKind::DependencyVersionChanged
                && risk.symbol == "express")
    );
    assert!(
        report
            .affected_tests
            .iter()
            .any(|test| test == "src/config.test.ts"),
        "affected tests: {:?}",
        report.affected_tests
    );
    assert_eq!(report.summary.total, report.risks.len());
    assert!(report.summary.high >= 1);
    assert!(report.summary.medium >= 1);
    assert!(report.to_markdown().contains("Affected tests"));
    assert!(report.to_markdown().contains("3 high") || report.to_markdown().contains("high,"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_json_embeds_impact_report() {
    let dir = temp_repo("cli");
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string): string {\n  return \"Hello, \" + name;\n}\n",
    );
    write(
        &dir,
        "src/main.ts",
        "import { greet } from \"./helper\";\nconsole.log(greet(\"x\"));\n",
    );
    commit_all(&dir, "initial");
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string, loud: boolean): string {\n  return loud ? name : name;\n}\n",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_repotrim"))
        .args([
            "--repo",
            dir.to_str().unwrap(),
            "--budget",
            "500",
            "--impact",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let ledger: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        ledger["total_tokens"].as_u64().unwrap() <= 500,
        "total_tokens should respect budget"
    );
    let risks = ledger["impact"]["risks"].as_array().unwrap();
    assert!(
        risks.iter().any(|risk| {
            risk["kind"] == "public_signature_changed" && risk["symbol"] == "greet"
        })
    );

    let markdown = Command::new(env!("CARGO_BIN_EXE_repotrim"))
        .args([
            "--repo",
            dir.to_str().unwrap(),
            "--budget",
            "500",
            "--impact",
        ])
        .output()
        .unwrap();
    assert!(markdown.status.success());
    let stdout = String::from_utf8_lossy(&markdown.stdout);
    assert!(stdout.contains("## Potential breaking changes"));
    assert!(stdout.contains("Public function `greet` changed signature"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_include_callers_stats_and_fail_on() {
    let dir = temp_repo("cli-flags");
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string): string {\n  return \"Hello, \" + name;\n}\n",
    );
    write(
        &dir,
        "src/main.ts",
        "import { greet } from \"./helper\";\nconsole.log(greet(\"x\"));\n",
    );
    write(
        &dir,
        "src/service.ts",
        "import { greet } from \"./helper\";\nexport function run() {\n  return greet(\"service\");\n}\n",
    );
    commit_all(&dir, "initial");
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string, loud: boolean): string {\n  return loud ? name.toUpperCase() : name;\n}\n",
    );

    let output = Command::new(env!("CARGO_BIN_EXE_repotrim"))
        .args([
            "--repo",
            dir.to_str().unwrap(),
            "--budget",
            "800",
            "--impact",
            "--include-callers",
            "--stats",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let ledger: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let files = ledger["files"].as_array().unwrap();
    let service = files
        .iter()
        .find(|file| file["path"] == "src/service.ts")
        .expect("caller file included");
    assert_eq!(service["focal"], true, "caller should be focal");
    assert!(ledger["stats"]["original_tokens"].as_u64().unwrap() > 0);
    assert!(ledger["stats"]["saved_percent"].is_number());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("stats:"), "stderr: {stderr}");
    assert!(stderr.contains("saved"), "stderr: {stderr}");

    let failing = Command::new(env!("CARGO_BIN_EXE_repotrim"))
        .args([
            "--repo",
            dir.to_str().unwrap(),
            "--budget",
            "800",
            "--impact",
            "--fail-on",
            "high",
        ])
        .output()
        .unwrap();
    assert!(!failing.status.success());
    let stderr = String::from_utf8_lossy(&failing.stderr);
    assert!(stderr.contains("impact check failed"), "stderr: {stderr}");
    let stdout = String::from_utf8_lossy(&failing.stdout);
    assert!(stdout.contains("Potential breaking changes"));

    let _ = fs::remove_dir_all(&dir);
}
