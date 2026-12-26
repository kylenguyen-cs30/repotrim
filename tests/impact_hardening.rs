use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use repotrim::{ImpactOptions, RiskEvidence, RiskKind, analyze_repository_impact};

fn temp_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "repotrim-hardening-test-{name}-{}",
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
fn overload_removal_is_reported_without_collapsing_overloads() {
    let dir = temp_repo("overload");
    write(
        &dir,
        "Calc.java",
        "public class Calc {\n  public int add(int a, int b) { return a + b; }\n  public int add(int a, int b, int c) { return a + b + c; }\n}\n",
    );
    commit_all(&dir, "initial");
    write(
        &dir,
        "Calc.java",
        "public class Calc {\n  public int add(int a, int b) { return a + b; }\n}\n",
    );
    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    let removed: Vec<_> = report
        .risks
        .iter()
        .filter(|risk| risk.symbol == "Calc.add" && risk.kind == RiskKind::PublicSymbolRemoved)
        .collect();
    assert_eq!(removed.len(), 1, "risks: {report:?}");
    assert!(
        removed[0]
            .before
            .as_deref()
            .is_some_and(|sig| sig.contains("int c")),
        "removed overload should identify the 3-arg signature: {removed:?}"
    );
    assert!(
        !report
            .risks
            .iter()
            .any(|risk| risk.symbol == "Calc.add" && risk.kind == RiskKind::PublicSignatureChanged),
        "the surviving 2-arg overload must not be reported as changed"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn references_use_ast_and_follow_import_aliases() {
    let dir = temp_repo("refs");
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string): string {\n  return \"Hello, \" + name;\n}\n",
    );
    write(
        &dir,
        "src/main.ts",
        "import { greet as hello } from \"./helper\";\nconsole.log(hello(\"world\"));\n",
    );
    write(
        &dir,
        "src/noise.ts",
        "// greet only in a comment\nconst message = \"greet only in a string\";\nexport const other = 1;\n",
    );
    commit_all(&dir, "initial");
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string, loud: boolean): string {\n  return loud ? name.toUpperCase() : name;\n}\n",
    );
    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    let risk = report
        .risks
        .iter()
        .find(|risk| risk.symbol == "greet")
        .expect("greet signature risk");
    assert!(
        risk.references
            .iter()
            .any(|reference| reference.path == "src/main.ts"),
        "alias call should resolve: {:?}",
        risk.references
    );
    assert!(
        !risk
            .references
            .iter()
            .any(|reference| reference.path == "src/noise.ts"),
        "comments/strings must not count as references: {:?}",
        risk.references
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn manifest_parsers_handle_toml_pom_gradle_and_sql_ast() {
    let dir = temp_repo("manifests");
    write(
        &dir,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\nanyhow = { version = \"1\" }\n",
    );
    write(
        &dir,
        "pyproject.toml",
        "[project]\nname = \"demo\"\ndependencies = [\"fastapi==0.1.0\", \"pydantic>=2\"]\n",
    );
    write(
        &dir,
        "pom.xml",
        "<project><dependencies><dependency><groupId>com.example</groupId><artifactId>old-lib</artifactId><version>1.0</version></dependency></dependencies></project>\n",
    );
    write(
        &dir,
        "build.gradle",
        "dependencies {\n  implementation 'org.demo:dep-a:1.0'\n}\n",
    );
    write(
        &dir,
        "migrations/001.sql",
        "CREATE TABLE users (id INT, name TEXT);\n",
    );
    commit_all(&dir, "initial");
    write(
        &dir,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"2\"\n",
    );
    write(
        &dir,
        "pyproject.toml",
        "[project]\nname = \"demo\"\ndependencies = [\"fastapi==0.2.0\", \"pydantic>=2\"]\n",
    );
    write(
        &dir,
        "pom.xml",
        "<project><dependencies><dependency><groupId>com.example</groupId><artifactId>old-lib</artifactId><version>2.0</version></dependency></dependencies></project>\n",
    );
    write(
        &dir,
        "build.gradle",
        "dependencies {\n  implementation 'org.demo:dep-b:1.0'\n}\n",
    );
    write(
        &dir,
        "migrations/001.sql",
        "CREATE TABLE users (id INT, name TEXT);\nALTER TABLE users\n  DROP COLUMN name;\n",
    );
    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    let has = |kind: RiskKind, symbol: &str| {
        report
            .risks
            .iter()
            .any(|risk| risk.kind == kind && risk.symbol == symbol)
    };
    assert!(
        has(RiskKind::DependencyVersionChanged, "serde"),
        "{report:?}"
    );
    assert!(has(RiskKind::DependencyRemoved, "anyhow"), "{report:?}");
    assert!(
        has(RiskKind::DependencyVersionChanged, "fastapi"),
        "{report:?}"
    );
    assert!(
        has(RiskKind::DependencyVersionChanged, "old-lib"),
        "{report:?}"
    );
    assert!(has(RiskKind::DependencyRemoved, "dep-a"), "{report:?}");
    assert!(
        report
            .risks
            .iter()
            .any(|risk| risk.kind == RiskKind::SqlSchemaChanged
                && risk
                    .after
                    .as_deref()
                    .is_some_and(|sql| sql.contains("drop column name"))),
        "SQL parser should identify destructive DDL: {report:?}"
    );
    assert!(
        report
            .risks
            .iter()
            .all(|risk| risk.evidence == RiskEvidence::Heuristic)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn env_vars_are_detected_from_ast_not_comments() {
    let dir = temp_repo("env");
    write(
        &dir,
        "src/App.java",
        "public class App {\n  // System.getenv(\"GHOST_KEY\")\n  String a = System.getenv(\"JAVA_KEY\");\n  String b = System.getenv(\"KEEP_KEY\");\n}\n",
    );
    commit_all(&dir, "initial");
    write(
        &dir,
        "src/App.java",
        "public class App {\n  // System.getenv(\"GHOST_KEY\")\n  String b = System.getenv(\"KEEP_KEY\");\n}\n",
    );
    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    assert!(
        report
            .risks
            .iter()
            .any(|risk| risk.kind == RiskKind::EnvVarRemoved && risk.symbol == "JAVA_KEY"),
        "risks: {report:?}"
    );
    assert!(
        !report.risks.iter().any(|risk| risk.symbol == "GHOST_KEY"),
        "comment text must not become an env risk: {report:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deep_cargo_check_confirms_real_type_error() {
    let dir = temp_repo("deep-rust");
    write(
        &dir,
        "Cargo.toml",
        "[package]\nname = \"deepdemo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write(
        &dir,
        "src/main.rs",
        "fn main() {\n    let _value: i32 = 1;\n}\n",
    );
    commit_all(&dir, "initial");
    write(
        &dir,
        "src/main.rs",
        "fn main() {\n    let _value: i32 = \"oops\";\n}\n",
    );

    // Default (deep disabled) has no confirmed verdict.
    let shallow = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    assert!(
        !shallow
            .risks
            .iter()
            .any(|risk| risk.kind == RiskKind::DiagnosticError)
    );
    assert!(shallow.deep_tool_runs.is_empty());

    // Deep without explicit allow_toolchain must not spawn tools.
    let gated = analyze_repository_impact(
        &dir,
        &ImpactOptions {
            deep: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        gated
            .risks
            .iter()
            .all(|risk| risk.kind != RiskKind::DiagnosticError)
    );
    assert!(
        gated
            .warnings
            .iter()
            .any(|warning| warning.contains("allow-toolchain"))
    );

    // Opt-in deep mode runs cargo check offline and marks the diagnostic confirmed.
    let deep = analyze_repository_impact(
        &dir,
        &ImpactOptions {
            deep: true,
            allow_toolchain: true,
            tool_timeout_secs: 120,
            ..Default::default()
        },
    )
    .unwrap();
    let diagnostic = deep
        .risks
        .iter()
        .find(|risk| risk.kind == RiskKind::DiagnosticError)
        .unwrap_or_else(|| panic!("no confirmed diagnostic: {:?}", deep.warnings));
    assert_eq!(diagnostic.evidence, RiskEvidence::Confirmed);
    assert_eq!(diagnostic.path, "src/main.rs");
    assert!(
        diagnostic.message.contains("mismatched types") || diagnostic.symbol == "E0308",
        "diagnostic: {diagnostic:?}"
    );
    assert!(
        deep.deep_tool_runs
            .iter()
            .any(|run| run.tool == "cargo check" && run.status == "ran"),
        "tool runs: {:?}",
        deep.deep_tool_runs
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deep_tsc_confirms_real_type_error_when_installed() {
    if Command::new("tsc").arg("--version").output().is_err() {
        eprintln!("skipping tsc deep test: tsc not installed");
        return;
    }
    let dir = temp_repo("deep-ts");
    write(
        &dir,
        "tsconfig.json",
        "{\"compilerOptions\":{\"strict\":true,\"noEmit\":true,\"target\":\"ES2020\",\"module\":\"commonjs\"}}\n",
    );
    write(&dir, "src/index.ts", "export const value: number = 1;\n");
    commit_all(&dir, "initial");
    write(
        &dir,
        "src/index.ts",
        "export const value: number = \"wrong\";\n",
    );
    let report = analyze_repository_impact(
        &dir,
        &ImpactOptions {
            deep: true,
            allow_toolchain: true,
            tool_timeout_secs: 60,
            ..Default::default()
        },
    )
    .unwrap();
    let diagnostic = report
        .risks
        .iter()
        .find(|risk| risk.kind == RiskKind::DiagnosticError)
        .unwrap_or_else(|| {
            panic!(
                "no tsc diagnostic: {:?} {:?}",
                report.warnings, report.deep_tool_runs
            )
        });
    assert_eq!(diagnostic.evidence, RiskEvidence::Confirmed);
    assert_eq!(diagnostic.path, "src/index.ts");
    assert!(
        report
            .deep_tool_runs
            .iter()
            .any(|run| run.tool == "tsc" && run.status == "ran"),
        "tool runs: {:?}",
        report.deep_tool_runs
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reference_alias_closure_follows_reexport_chains() {
    let dir = temp_repo("alias-closure");
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string): string { return name; }\n",
    );
    write(
        &dir,
        "src/mid.ts",
        "export { greet as hello } from \"./helper\";\n",
    );
    write(
        &dir,
        "src/main.ts",
        "import { hello as hi } from \"./mid\";\nconsole.log(hi(\"x\"));\n",
    );
    commit_all(&dir, "initial");
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string, loud: boolean): string { return loud ? name : name; }\n",
    );
    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    let risk = report
        .risks
        .iter()
        .find(|risk| risk.symbol == "greet")
        .unwrap();
    assert!(
        risk.references
            .iter()
            .any(|reference| reference.path == "src/main.ts"),
        "transitive alias call should resolve: {:?}",
        risk.references
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn commonjs_exports_are_extracted() {
    let dir = temp_repo("commonjs");
    write(
        &dir,
        "src/helper.js",
        "exports.greet = function(name) {\n  return name;\n};\n",
    );
    commit_all(&dir, "initial");
    write(
        &dir,
        "src/helper.js",
        "exports.greet = function(name, loud) {\n  return loud ? name : name;\n};\n",
    );
    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    assert!(
        report
            .risks
            .iter()
            .any(|risk| risk.symbol == "greet" && risk.kind == RiskKind::PublicSignatureChanged),
        "risks: {report:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}
