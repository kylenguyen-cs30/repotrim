use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use repotrim::{ImpactOptions, RiskKind, analyze_repository_impact};

fn temp_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("repotrim-bench-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .status()
        .unwrap();
    assert!(status.success());
    for args in [
        ["config", "user.email", "bench@example.com"],
        ["config", "user.name", "Bench"],
    ] {
        let status = Command::new("git")
            .args(args)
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
    let add = Command::new("git")
        .args(["add", "-A"])
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(add.success());
    let commit = Command::new("git")
        .args(["commit", "-qm", "baseline"])
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(commit.success());
}

struct Case {
    name: &'static str,
    baseline: Vec<(&'static str, &'static str)>,
    modified: Vec<(&'static str, &'static str)>,
    expected: Vec<(&'static str, &'static str, RiskKind)>,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "ts_signature_change",
            baseline: vec![
                (
                    "src/helper.ts",
                    "export function greet(name: string): string {\n  return \"Hi \" + name;\n}\n",
                ),
                (
                    "src/main.ts",
                    "import { greet as hello } from \"./helper\";\nconsole.log(hello(\"x\"));\n",
                ),
            ],
            modified: vec![(
                "src/helper.ts",
                "export function greet(name: string, loud: boolean): string {\n  return loud ? name.toUpperCase() : name;\n}\n",
            )],
            expected: vec![("src/helper.ts", "greet", RiskKind::PublicSignatureChanged)],
        },
        Case {
            name: "ts_removed_export",
            baseline: vec![(
                "src/helper.ts",
                "export function greet(): void {}\nexport function farewell(): void {}\n",
            )],
            modified: vec![("src/helper.ts", "export function greet(): void {}\n")],
            expected: vec![("src/helper.ts", "farewell", RiskKind::PublicSymbolRemoved)],
        },
        Case {
            name: "ts_body_only_no_risk",
            baseline: vec![(
                "src/helper.ts",
                "export function greet(name: string): string {\n  return name;\n}\n",
            )],
            modified: vec![(
                "src/helper.ts",
                "export function greet(name: string): string {\n  const v = name.trim();\n  return v;\n}\n",
            )],
            expected: vec![],
        },
        Case {
            name: "ts_export_list",
            baseline: vec![(
                "src/helper.ts",
                "function hidden(a: string): string {\n  return a;\n}\nexport { hidden };\n",
            )],
            modified: vec![(
                "src/helper.ts",
                "function hidden(a: string, b: number): string {\n  return a;\n}\nexport { hidden };\n",
            )],
            expected: vec![("src/helper.ts", "hidden", RiskKind::PublicSignatureChanged)],
        },
        Case {
            name: "java_overload_removed",
            baseline: vec![(
                "Calc.java",
                "public class Calc {\n  public int add(int a, int b) { return a + b; }\n  public int add(int a, int b, int c) { return a + b + c; }\n}\n",
            )],
            modified: vec![(
                "Calc.java",
                "public class Calc {\n  public int add(int a, int b) { return a + b; }\n}\n",
            )],
            expected: vec![
                ("Calc.java", "Calc", RiskKind::PublicSignatureChanged),
                ("Calc.java", "Calc.add", RiskKind::PublicSymbolRemoved),
            ],
        },
        Case {
            name: "java_overload_body_only",
            baseline: vec![(
                "Calc.java",
                "public class Calc {\n  public int add(int a, int b) { return a + b; }\n  public int add(int a, int b, int c) { return a + b + c; }\n}\n",
            )],
            modified: vec![(
                "Calc.java",
                "public class Calc {\n  public int add(int a, int b) { return b + a; }\n  public int add(int a, int b, int c) { return a + b + c; }\n}\n",
            )],
            expected: vec![],
        },
        Case {
            name: "python_env_removed",
            baseline: vec![(
                "src/env.py",
                "import os\n\ndef load():\n    return os.getenv(\"A\"), os.getenv(\"B\")\n",
            )],
            modified: vec![(
                "src/env.py",
                "import os\n\ndef load():\n    return os.getenv(\"A\")\n",
            )],
            expected: vec![("src/env.py", "B", RiskKind::EnvVarRemoved)],
        },
        Case {
            name: "python_dunder_all",
            baseline: vec![(
                "src/api.py",
                "__all__ = [\"exported\"]\n\ndef exported(value):\n    return value + 1\n\ndef internal(value):\n    return value + 2\n",
            )],
            modified: vec![(
                "src/api.py",
                "__all__ = [\"exported\"]\n\ndef internal(value):\n    return value + 2\n",
            )],
            expected: vec![("src/api.py", "exported", RiskKind::PublicSymbolRemoved)],
        },
        Case {
            name: "rust_pub_use_removed",
            baseline: vec![("src/lib.rs", "pub use inner::Thing;\npub fn keep() {}\n")],
            modified: vec![("src/lib.rs", "pub fn keep() {}\n")],
            expected: vec![("src/lib.rs", "Thing", RiskKind::PublicSymbolRemoved)],
        },
        Case {
            name: "css_selector_removed",
            baseline: vec![("site.css", ".btn { color: red; }\n.card { color: blue; }\n")],
            modified: vec![("site.css", ".card { color: blue; }\n")],
            expected: vec![("site.css", ".btn", RiskKind::CssSelectorRemoved)],
        },
        Case {
            name: "cargo_dependency_removed",
            baseline: vec![(
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\nanyhow = \"1\"\n",
            )],
            modified: vec![(
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\n",
            )],
            expected: vec![("Cargo.toml", "anyhow", RiskKind::DependencyRemoved)],
        },
        Case {
            name: "sql_destructive_ddl",
            baseline: vec![(
                "migrations/001.sql",
                "CREATE TABLE users (id INT, name TEXT);\n",
            )],
            modified: vec![(
                "migrations/001.sql",
                "CREATE TABLE users (id INT, name TEXT);\nALTER TABLE users DROP COLUMN name;\n",
            )],
            expected: vec![(
                "migrations/001.sql",
                "alter table users drop column name",
                RiskKind::SqlSchemaChanged,
            )],
        },
    ]
}

#[test]
fn impact_accuracy_benchmark_reports_raw_values() {
    let started = Instant::now();
    let mut total_tp = 0usize;
    let mut total_fp = 0usize;
    let mut total_fn = 0usize;
    let mut reference_hits = 0usize;
    let mut reference_false_positives = 0usize;

    for case in cases() {
        let dir = temp_repo(case.name);
        for (path, content) in &case.baseline {
            write(&dir, path, content);
        }
        commit_all(&dir);
        for (path, content) in &case.modified {
            write(&dir, path, content);
        }
        let report = analyze_repository_impact(&dir, &ImpactOptions::default()).unwrap();
        let actual: BTreeSet<(String, String, RiskKind)> = report
            .risks
            .iter()
            .map(|risk| (risk.path.clone(), risk.symbol.clone(), risk.kind.clone()))
            .collect();
        let expected: BTreeSet<(String, String, RiskKind)> = case
            .expected
            .iter()
            .map(|(path, symbol, kind)| (path.to_string(), symbol.to_string(), kind.clone()))
            .collect();
        let tp = expected.intersection(&actual).count();
        let fp = actual.difference(&expected).count();
        let fn_count = expected.difference(&actual).count();
        total_tp += tp;
        total_fp += fp;
        total_fn += fn_count;

        if case.name == "ts_signature_change" {
            let risk = report
                .risks
                .iter()
                .find(|risk| risk.symbol == "greet")
                .unwrap();
            for reference in &risk.references {
                if reference.path == "src/main.ts" {
                    reference_hits += 1;
                } else {
                    reference_false_positives += 1;
                }
            }
        }
        println!(
            "BENCH {:<26} expected={} actual={} tp={} fp={} fn={} precision={:.3} recall={:.3}",
            case.name,
            expected.len(),
            actual.len(),
            tp,
            fp,
            fn_count,
            if actual.is_empty() {
                1.0
            } else {
                tp as f64 / actual.len() as f64
            },
            if expected.is_empty() {
                1.0
            } else {
                tp as f64 / expected.len() as f64
            },
        );
        if fp > 0 || fn_count > 0 {
            println!("  EXPECTED: {expected:?}");
            println!("  ACTUAL:   {actual:?}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    let total_actual = total_tp + total_fp;
    let total_expected = total_tp + total_fn;
    let precision = if total_actual == 0 {
        1.0
    } else {
        total_tp as f64 / total_actual as f64
    };
    let recall = if total_expected == 0 {
        1.0
    } else {
        total_tp as f64 / total_expected as f64
    };
    println!(
        "BENCH TOTAL tp={total_tp} fp={total_fp} fn={total_fn} precision={precision:.4} recall={recall:.4} alias_reference_hits={reference_hits} reference_false_positives={reference_false_positives} elapsed_ms={}",
        started.elapsed().as_millis()
    );
    assert!(precision >= 0.95, "precision too low: {precision}");
    assert!(recall >= 0.95, "recall too low: {recall}");
    assert_eq!(reference_false_positives, 0);
    assert!(reference_hits >= 1);
}
