use std::fs;
use std::path::{Path, PathBuf};

use repotrim::{RepoTrimOptions, RepotrimError, SkipReason, TRUNCATION_MARKER, trim_repository};

fn temp_repo(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("repotrim-repo-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, rel: &str, content: impl AsRef<[u8]>) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

#[test]
fn mixed_repo_is_deterministic_and_prioritised() {
    let dir = temp_repo("mixed");
    write(&dir, "README.md", "# Demo\nA mixed-language repository.\n");
    write(
        &dir,
        "package.json",
        "{\"name\":\"demo\",\"dependencies\":{\"react\":\"^18\"}}\n",
    );
    write(&dir, "Cargo.toml", "[package]\nname = \"demo\"\n");
    write(&dir, "Dockerfile", "FROM rust:1-slim\n");
    write(&dir, ".github/workflows/ci.yml", "name: CI\non: push\n");
    write(
        &dir,
        "src/main.ts",
        "import { helper } from \"./helper\";\nexport function main() {\n  return helper();\n}\n",
    );
    write(
        &dir,
        "src/helper.ts",
        "export function helper() {\n  const secret = 42;\n  return secret;\n}\n",
    );
    write(
        &dir,
        "app.py",
        "from utils import add\n\nprint(add(1, 2))\n",
    );
    write(&dir, "utils.py", "def add(a, b):\n    return a + b\n");
    write(
        &dir,
        "src/lib.rs",
        "pub fn greeting() -> &'static str {\n    \"hi\"\n}\n",
    );
    write(
        &dir,
        "services/worker/main.go",
        "package main\nfunc main() { println(\"work\") }\n",
    );
    write(
        &dir,
        "java/Foo.java",
        "public class Foo { public static void main(String[] args) {} }\n",
    );
    write(
        &dir,
        "tests/unit.test.ts",
        "export const t = () => { throw new Error(\"test\"); };\n",
    );
    write(&dir, "ignored.rs", "pub fn ignored() {}\n");
    write(&dir, ".gitignore", "ignored.rs\nignored_dir/\n");
    write(&dir, "ignored_dir/x.rs", "pub fn nope() {}\n");
    write(&dir, "node_modules/pkg/index.js", "module.exports = 1;\n");
    write(&dir, "vendor/lib.rs", "pub fn vendored() {}\n");
    write(&dir, "target/debug/out.rs", "pub fn built() {}\n");
    write(&dir, "build/gen.rs", "pub fn built() {}\n");
    write(
        &dir,
        ".git/config",
        "[core]\n\trepositoryformatversion = 0\n",
    );
    write(&dir, "Cargo.lock", "# lockfile\n");
    write(&dir, "src/binary.rs", [b'p', b'u', b'b', 0, b'f', b'n']);
    write(&dir, "src/latin.rs", [0xff, 0xfe, 0xfd]);
    write(&dir, "src/big.rs", "x".repeat(500));

    let options = RepoTrimOptions {
        max_file_bytes: 200,
        ..Default::default()
    };
    let first = trim_repository(&dir, &options).expect("repo trims");
    let second = trim_repository(&dir, &options).expect("repo trims again");
    assert_eq!(first, second, "output must be deterministic");
    assert!(first.total_tokens <= options.token_budget);
    assert_eq!(
        first.total_tokens,
        first.files.iter().map(|f| f.tokens).sum::<usize>()
    );

    let paths: Vec<&str> = first.files.iter().map(|f| f.path.as_str()).collect();
    for expected in [
        "README.md",
        "package.json",
        "Cargo.toml",
        "Dockerfile",
        ".github/workflows/ci.yml",
        "src/main.ts",
        "src/helper.ts",
        "app.py",
        "utils.py",
        "src/lib.rs",
        "services/worker/main.go",
        "java/Foo.java",
        "tests/unit.test.ts",
    ] {
        assert!(paths.contains(&expected), "missing {expected} in {paths:?}");
    }
    for absent in [
        "ignored.rs",
        "ignored_dir/x.rs",
        "node_modules/pkg/index.js",
        "vendor/lib.rs",
        "target/debug/out.rs",
        "build/gen.rs",
        ".git/config",
        "Cargo.lock",
        "src/binary.rs",
        "src/latin.rs",
        "src/big.rs",
    ] {
        assert!(!paths.contains(&absent), "unexpected {absent}");
    }

    // Allowlisted project files are ordered ahead of source files.
    let idx = |path: &str| paths.iter().position(|p| *p == path).unwrap();
    assert!(idx("README.md") < idx("package.json"));
    assert!(idx("Cargo.toml") < idx("Dockerfile"));
    assert!(idx("Dockerfile") < idx(".github/workflows/ci.yml"));
    assert!(idx(".github/workflows/ci.yml") < idx("src/main.ts"));
    // Low-priority test path comes after regular source.
    assert!(idx("java/Foo.java") < idx("tests/unit.test.ts"));

    let file = |path: &str| first.files.iter().find(|f| f.path == path).unwrap();
    // Deep TS/Python graph: focal full, dependency pruned.
    assert!(file("src/main.ts").focal);
    assert!(file("src/main.ts").content.contains("helper()"));
    assert!(!file("src/helper.ts").focal);
    assert!(!file("src/helper.ts").content.contains("secret = 42"));
    assert!(file("src/helper.ts").content.contains('…'));
    assert!(file("app.py").focal);
    assert!(!file("utils.py").focal);
    assert!(!file("utils.py").content.contains("return a + b"));
    // Generic language raw files + fence tags.
    assert_eq!(file("src/main.ts").language, "ts");
    assert_eq!(file("src/lib.rs").language, "rust");
    assert!(file("src/lib.rs").content.contains("pub fn greeting"));
    assert_eq!(file("services/worker/main.go").language, "go");
    assert_eq!(file("Dockerfile").language, "dockerfile");
    assert_eq!(file(".github/workflows/ci.yml").language, "yaml");

    // Skip reasons are recorded for lockfiles/binary/invalid UTF-8/too-large.
    let skip_reason = |path: &str| {
        first
            .skipped
            .iter()
            .find(|s| s.path == path)
            .map(|s| s.reason)
    };
    assert_eq!(skip_reason("Cargo.lock"), Some(SkipReason::Ignored));
    assert_eq!(skip_reason("src/binary.rs"), Some(SkipReason::Binary));
    assert_eq!(skip_reason("src/latin.rs"), Some(SkipReason::NotUtf8));
    assert_eq!(skip_reason("src/big.rs"), Some(SkipReason::TooLarge));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn repo_mode_prunes_deep_go_and_rust_dependencies() {
    let dir = temp_repo("deep-new-languages");
    write(&dir, "README.md", "# Demo\n");
    write(&dir, "go.mod", "module example.com/demo\n\ngo 1.22\n");
    write(
        &dir,
        "cmd/app/main.go",
        "package main\nimport \"example.com/demo/internal/store\"\nfunc main() {\n    println(store.Open())\n}\n",
    );
    write(
        &dir,
        "internal/store/db.go",
        "package store\nfunc Open() int {\n    secret := 42\n    return secret\n}\n",
    );
    write(
        &dir,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    );
    write(
        &dir,
        "src/main.rs",
        "mod util;\nfn main() {\n    println!(\"{}\", util::greet());\n}\n",
    );
    write(
        &dir,
        "src/util.rs",
        "pub fn greet() -> &'static str {\n    let secret = \"hello\";\n    secret\n}\n",
    );

    let trimmed = trim_repository(&dir, &RepoTrimOptions::default()).unwrap();
    let file = |path: &str| trimmed.files.iter().find(|f| f.path == path).unwrap();

    assert!(file("cmd/app/main.go").focal);
    assert!(file("cmd/app/main.go").content.contains("store.Open()"));
    assert!(!file("internal/store/db.go").focal);
    assert!(
        file("internal/store/db.go")
            .content
            .contains("func Open() int { … }")
    );
    assert!(
        !file("internal/store/db.go")
            .content
            .contains("secret := 42")
    );

    assert!(file("src/main.rs").focal);
    assert!(file("src/main.rs").content.contains("util::greet()"));
    assert!(!file("src/util.rs").focal);
    assert!(
        file("src/util.rs")
            .content
            .contains("pub fn greet() -> &'static str { … }")
    );
    assert!(
        !file("src/util.rs")
            .content
            .contains("let secret = \"hello\"")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tiny_budget_truncates_first_source_with_marker() {
    let dir = temp_repo("truncate");
    write(&dir, "README.md", "# Demo\n");
    let large = "fn main() {\n".to_string() + &"    println!(\"hello\");\n".repeat(200);
    write(&dir, "src/main.rs", large);

    let readme_tokens = repotrim::count("# Demo\n");
    let budget = readme_tokens + 60;
    let trimmed = trim_repository(
        &dir,
        &RepoTrimOptions {
            token_budget: budget,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(trimmed.total_tokens <= budget);
    let main = trimmed
        .files
        .iter()
        .find(|f| f.path == "src/main.rs")
        .unwrap();
    assert!(main.content.ends_with(TRUNCATION_MARKER));
    assert!(main.tokens <= 60);
    assert!(trimmed.warnings.iter().any(|w| w.contains("truncated")));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn budget_skips_non_fitting_files_once_a_source_is_included() {
    let dir = temp_repo("budget");
    write(&dir, "README.md", "# Demo\n");
    write(&dir, "a.rs", "fn a() {}\n");
    write(
        &dir,
        "b.rs",
        "fn b() {\n".to_string() + &"    let x = 1;\n".repeat(500) + "}\n",
    );

    let base = repotrim::count("# Demo\n") + repotrim::count("fn a() {}\n");
    let budget = base + 10;
    let trimmed = trim_repository(
        &dir,
        &RepoTrimOptions {
            token_budget: budget,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(trimmed.total_tokens <= budget);
    let paths: Vec<&str> = trimmed.files.iter().map(|f| f.path.as_str()).collect();
    assert!(paths.contains(&"README.md"));
    assert!(paths.contains(&"a.rs"));
    assert!(!paths.contains(&"b.rs"));
    assert!(
        trimmed
            .skipped
            .iter()
            .any(|s| s.path == "b.rs" && s.reason == SkipReason::BudgetExceeded)
    );
    assert!(!trimmed.warnings.iter().any(|w| w.contains("truncated")));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn zero_budget_returns_empty_result() {
    let dir = temp_repo("zero");
    write(&dir, "src/main.rs", "fn main() {}\n");
    let trimmed = trim_repository(
        &dir,
        &RepoTrimOptions {
            token_budget: 0,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(trimmed.files.is_empty());
    assert_eq!(trimmed.total_tokens, 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn explicit_focal_files_override_auto_selection() {
    let dir = temp_repo("focal");
    write(
        &dir,
        "entry.ts",
        "import { dep } from \"./dep\";\nexport const entry = dep;\n",
    );
    write(&dir, "dep.ts", "export function dep() {\n  return 1;\n}\n");
    write(&dir, "main.ts", "export const main = () => 2;\n");

    let trimmed = trim_repository(
        &dir,
        &RepoTrimOptions {
            focal_files: vec![PathBuf::from("entry.ts")],
            ..Default::default()
        },
    )
    .unwrap();
    let paths: Vec<&str> = trimmed.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths[0], "entry.ts");
    let file = |p: &str| trimmed.files.iter().find(|f| f.path == p).unwrap();
    assert!(file("entry.ts").focal);
    assert!(!file("dep.ts").focal);
    assert!(!file("dep.ts").content.contains("return 1;"));
    // main.ts was not auto-selected as a focal graph root.
    assert!(file("main.ts").content.contains("() => 2"));
    assert!(
        paths.iter().position(|p| *p == "dep.ts").unwrap()
            < paths.iter().position(|p| *p == "main.ts").unwrap()
    );

    let missing = trim_repository(
        &dir,
        &RepoTrimOptions {
            focal_files: vec![PathBuf::from("nope.ts")],
            ..Default::default()
        },
    );
    assert!(matches!(missing, Err(RepotrimError::InvalidFocalFile(_))));

    let outside = trim_repository(
        &dir,
        &RepoTrimOptions {
            focal_files: vec![PathBuf::from("../outside.ts")],
            ..Default::default()
        },
    );
    assert!(matches!(outside, Err(RepotrimError::InvalidFocalFile(_))));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn visited_cap_stops_and_reports_warning() {
    let dir = temp_repo("cap");
    write(&dir, "a.txt", "alpha\n");
    write(&dir, "b.txt", "beta\n");
    write(&dir, "c.txt", "gamma\n");

    let trimmed = trim_repository(
        &dir,
        &RepoTrimOptions {
            max_visited_files: 2,
            ..Default::default()
        },
    )
    .unwrap();
    let paths: Vec<&str> = trimmed.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, vec!["a.txt", "b.txt"]);
    assert!(
        trimmed
            .skipped
            .iter()
            .any(|s| s.path == "c.txt" && s.reason == SkipReason::VisitedCap)
    );
    assert!(
        trimmed
            .warnings
            .iter()
            .any(|w| w.contains("visited file cap"))
    );

    let _ = fs::remove_dir_all(&dir);
}
