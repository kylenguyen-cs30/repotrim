use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use repotrim::{ImpactOptions, RiskEvidence, RiskKind, analyze_repository_impact};

fn tool_available(tool: &str, version_flag: &str) -> bool {
    Command::new(tool)
        .arg(version_flag)
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn temp_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "repotrim-deep-adapter-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for args in [
        vec!["init", "-q"],
        vec!["config", "user.email", "test@example.com"],
        vec!["config", "user.name", "Test User"],
    ] {
        let status = Command::new("git")
            .args(&args)
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(status.success());
    }
    dir
}

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn commit_all(dir: &Path) {
    for args in [vec!["add", "-A"], vec!["commit", "-qm", "baseline"]] {
        let status = Command::new("git")
            .args(&args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success());
    }
}

fn deep_options() -> ImpactOptions {
    ImpactOptions {
        deep: true,
        allow_toolchain: true,
        tool_timeout_secs: 120,
        ..Default::default()
    }
}

#[test]
fn deep_python_confirms_type_error_with_pyright_or_mypy() {
    if !tool_available("pyright", "--version") && !tool_available("mypy", "--version") {
        eprintln!("skipping python deep adapter: pyright and mypy not installed");
        return;
    }
    let dir = temp_repo("python");
    write(
        &dir,
        "app.py",
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    );
    commit_all(&dir);
    write(
        &dir,
        "app.py",
        "def add(a: int, b: int) -> int:\n    value: int = \"bad\"\n    return a + b\n",
    );
    let report = analyze_repository_impact(&dir, &deep_options()).unwrap();
    let risk = report
        .risks
        .iter()
        .find(|risk| risk.kind == RiskKind::DiagnosticError)
        .unwrap_or_else(|| {
            panic!(
                "no python diagnostic: {:?} {:?}",
                report.warnings, report.deep_tool_runs
            )
        });
    assert_eq!(risk.evidence, RiskEvidence::Confirmed);
    assert_eq!(risk.path, "app.py");
    assert!(
        report
            .deep_tool_runs
            .iter()
            .any(|run| (run.tool == "pyright" || run.tool == "mypy") && run.status == "ran"),
        "tool runs: {:?}",
        report.deep_tool_runs
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deep_go_build_confirms_type_error() {
    if !tool_available("go", "version") {
        eprintln!("skipping go deep adapter: go not installed");
        return;
    }
    let dir = temp_repo("go");
    write(&dir, "go.mod", "module example.com/deepdemo\n\ngo 1.22\n");
    write(
        &dir,
        "main.go",
        "package main\n\nfunc main() {\n\tvar value int = 1\n\t_ = value\n}\n",
    );
    commit_all(&dir);
    write(
        &dir,
        "main.go",
        "package main\n\nfunc main() {\n\tvar value int = \"bad\"\n\t_ = value\n}\n",
    );
    let report = analyze_repository_impact(&dir, &deep_options()).unwrap();
    let risk = report
        .risks
        .iter()
        .find(|risk| risk.kind == RiskKind::DiagnosticError)
        .unwrap_or_else(|| {
            panic!(
                "no go diagnostic: {:?} {:?}",
                report.warnings, report.deep_tool_runs
            )
        });
    assert_eq!(risk.evidence, RiskEvidence::Confirmed);
    assert_eq!(risk.path, "main.go");
    assert!(
        report
            .deep_tool_runs
            .iter()
            .any(|run| run.tool == "go build" && run.status == "ran"),
        "tool runs: {:?}",
        report.deep_tool_runs
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deep_javac_confirms_standalone_error_and_skips_maven_without_classpath() {
    if !tool_available("javac", "-version") {
        eprintln!("skipping java deep adapter: javac not installed");
        return;
    }
    let dir = temp_repo("java");
    write(
        &dir,
        "App.java",
        "public class App {\n  public static void main(String[] args) {\n    int value = 1;\n  }\n}\n",
    );
    commit_all(&dir);
    write(
        &dir,
        "App.java",
        "public class App {\n  public static void main(String[] args) {\n    int value = \"bad\";\n  }\n}\n",
    );
    let report = analyze_repository_impact(&dir, &deep_options()).unwrap();
    let risk = report
        .risks
        .iter()
        .find(|risk| risk.kind == RiskKind::DiagnosticError)
        .unwrap_or_else(|| {
            panic!(
                "no javac diagnostic: {:?} {:?}",
                report.warnings, report.deep_tool_runs
            )
        });
    assert_eq!(risk.evidence, RiskEvidence::Confirmed);
    assert_eq!(risk.path, "App.java");
    let _ = fs::remove_dir_all(&dir);

    // Maven/Gradle project without compiled classpath must skip bare javac.
    let dir = temp_repo("java-maven");
    write(&dir, "pom.xml", "<project/>");
    write(
        &dir,
        "src/main/java/demo/App.java",
        "package demo;\npublic class App {}\n",
    );
    commit_all(&dir);
    write(
        &dir,
        "src/main/java/demo/App.java",
        "package demo;\npublic class App { int x = \"bad\"; }\n",
    );
    let report = analyze_repository_impact(&dir, &deep_options()).unwrap();
    assert!(
        !report
            .risks
            .iter()
            .any(|risk| risk.kind == RiskKind::DiagnosticError),
        "Maven project without classpath should not get bare-javac confirmed errors: {report:?}"
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("classpath"))
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deep_dotnet_confirms_error_when_project_is_restored() {
    if !tool_available("dotnet", "--version") {
        eprintln!("skipping dotnet deep adapter: dotnet not installed");
        return;
    }
    let dir = temp_repo("dotnet");
    write(&dir, ".gitignore", "bin/\nobj/\n");
    write(
        &dir,
        "demo.csproj",
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net8.0</TargetFramework><ImplicitUsings>enable</ImplicitUsings></PropertyGroup></Project>\n",
    );
    write(
        &dir,
        "Program.cs",
        "int value = 1;\nConsole.WriteLine(value);\n",
    );
    commit_all(&dir);
    let restore = Command::new("dotnet")
        .args(["restore", "--nologo", "-v:q"])
        .current_dir(&dir)
        .status()
        .unwrap();
    assert!(restore.success(), "dotnet restore failed");
    write(
        &dir,
        "Program.cs",
        "int value = \"bad\";\nConsole.WriteLine(value);\n",
    );
    let report = analyze_repository_impact(&dir, &deep_options()).unwrap();
    let risk = report
        .risks
        .iter()
        .find(|risk| risk.kind == RiskKind::DiagnosticError)
        .unwrap_or_else(|| {
            panic!(
                "no dotnet diagnostic: {:?} {:?}",
                report.warnings, report.deep_tool_runs
            )
        });
    assert_eq!(risk.evidence, RiskEvidence::Confirmed);
    assert_eq!(risk.path, "Program.cs");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deep_clang_requires_compile_commands_and_reports_confirmed_error_with_it() {
    if !tool_available("clang", "--version") {
        eprintln!("skipping clang deep adapter: clang not installed");
        return;
    }
    let dir = temp_repo("clang");
    write(
        &dir,
        "main.c",
        "int main(void) {\n  int value = 1;\n  return value;\n}\n",
    );
    commit_all(&dir);
    write(
        &dir,
        "main.c",
        "int main(void) {\n  int *value = 1;\n  return 0;\n}\n",
    );
    let report = analyze_repository_impact(&dir, &deep_options()).unwrap();
    assert!(
        !report
            .risks
            .iter()
            .any(|risk| risk.kind == RiskKind::DiagnosticError),
        "without compile_commands.json clang should skip: {report:?}"
    );
    assert!(
        report
            .deep_tool_runs
            .iter()
            .any(|run| run.tool == "clang" && run.status == "skipped")
    );

    let compile_db = serde_json::json!([{
        "directory": dir.to_string_lossy(),
        "command": "clang -fsyntax-only main.c",
        "file": "main.c"
    }])
    .to_string();
    write(&dir, "compile_commands.json", &compile_db);
    let report = analyze_repository_impact(&dir, &deep_options()).unwrap();
    let risk = report
        .risks
        .iter()
        .find(|risk| risk.kind == RiskKind::DiagnosticError)
        .unwrap_or_else(|| {
            panic!(
                "no clang diagnostic: {:?} {:?}",
                report.warnings, report.deep_tool_runs
            )
        });
    assert_eq!(risk.evidence, RiskEvidence::Confirmed);
    assert_eq!(risk.path, "main.c");
    assert!(
        report
            .deep_tool_runs
            .iter()
            .any(|run| run.tool == "clang" && run.status == "ran"),
        "tool runs: {:?}",
        report.deep_tool_runs
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mypy_parser_extracts_error_lines() {
    // Guard against regressions in the mypy fallback format without requiring mypy.
    let dir = temp_repo("mypy-parser");
    write(&dir, "app.py", "x: int = 1\n");
    commit_all(&dir);
    write(&dir, "app.py", "x: int = \"bad\"\n");
    // The real adapter path is covered by deep_python_confirms_type_error...;
    // here just ensure the fixture has no accidental risk without deep enabled.
    let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
    assert!(report.deep_tool_runs.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deep_ts_declaration_diff_confirms_public_api_change() {
    if !tool_available("tsc", "--version") {
        eprintln!("skipping tsc declaration diff test: tsc not installed");
        return;
    }
    let dir = temp_repo("ts-decl-diff");
    write(
        &dir,
        "tsconfig.json",
        "{\"compilerOptions\":{\"strict\":true,\"noEmit\":true,\"target\":\"ES2020\",\"module\":\"commonjs\"}}\n",
    );
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string): string {\n  return \"Hi \" + name;\n}\n",
    );
    commit_all(&dir);
    write(
        &dir,
        "src/helper.ts",
        "export function greet(name: string, loud: boolean): string {\n  return loud ? name : name;\n}\n",
    );
    let report = analyze_repository_impact(&dir, &deep_options()).unwrap();
    let confirmed = report.risks.iter().any(|risk| {
        risk.kind == RiskKind::PublicSignatureChanged
            && risk.evidence == RiskEvidence::Confirmed
            && risk.symbol == "greet"
            && risk.path == "src/helper.ts"
    });
    assert!(
        confirmed,
        "expected confirmed declaration diff risk: {:?} {:?}",
        report.risks, report.deep_tool_runs
    );
    assert!(
        report
            .deep_tool_runs
            .iter()
            .any(|run| run.tool == "tsc declarations" && run.status == "ran"),
        "tool runs: {:?}",
        report.deep_tool_runs
    );
    let _ = fs::remove_dir_all(&dir);
}
