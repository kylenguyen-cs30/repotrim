use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("repotrim-cli-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

#[test]
fn existing_file_mode_still_works() {
    let dir = temp_repo("file-mode");
    write(&dir, "a.ts", "export const a = 1;\n");
    let output = Command::new(env!("CARGO_BIN_EXE_repotrim"))
        .arg(dir.join("a.ts"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("## a.ts"));
    assert!(stdout.contains("export const a = 1;"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn repo_mode_markdown_and_json_respect_budget() {
    let dir = temp_repo("repo-mode");
    write(&dir, "README.md", "# CLI Demo\n");
    write(&dir, "src/main.rs", "fn main() { println!(\"hello\"); }\n");

    let markdown = Command::new(env!("CARGO_BIN_EXE_repotrim"))
        .args(["--repo", dir.to_str().unwrap(), "--budget", "200"])
        .output()
        .unwrap();
    assert!(
        markdown.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&markdown.stderr)
    );
    let stdout = String::from_utf8_lossy(&markdown.stdout);
    assert!(stdout.contains("## README.md"));
    assert!(stdout.contains("## src/main.rs"));
    assert!(stdout.contains("```rust"));

    let json = Command::new(env!("CARGO_BIN_EXE_repotrim"))
        .args(["--repo", dir.to_str().unwrap(), "--budget", "200", "--json"])
        .output()
        .unwrap();
    assert!(
        json.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&json.stderr)
    );
    let ledger: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    let total = ledger["total_tokens"].as_u64().unwrap();
    assert!(total <= 200, "total={total}");
    assert!(ledger["files"].as_array().unwrap().len() >= 2);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn repo_mode_rejects_missing_repo_and_conflicts() {
    let missing = Command::new(env!("CARGO_BIN_EXE_repotrim"))
        .args(["--repo", "/definitely/not/a/repo"])
        .output()
        .unwrap();
    assert!(!missing.status.success());
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(stderr.contains("repository root"), "stderr: {stderr}");

    let conflict = Command::new(env!("CARGO_BIN_EXE_repotrim"))
        .args(["a.ts", "--repo", "."])
        .output()
        .unwrap();
    assert!(!conflict.status.success());
}
