use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn temp_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("repotrim-mcp-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn mcp_stdio_lists_tools_and_trims_repository() {
    let dir = temp_repo("trim");
    fs::write(
        dir.join("README.md"),
        "# MCP Demo\nA tiny repository for the MCP smoke test.\n",
    )
    .unwrap();
    fs::write(
        dir.join("main.py"),
        "def greet(name):\n    return f\"hello {name}\"\n",
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_repotrim"))
        .arg("--mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        let requests = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            &format!(
                r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"trim_repository","arguments":{{"repo_root":{:?},"token_budget":500}}}}}}"#,
                dir.to_string_lossy()
            ),
        ];
        for request in requests {
            writeln!(stdin, "{request}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let responses: Vec<serde_json::Value> = stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        responses.len(),
        3,
        "notifications must not get responses: {stdout}"
    );
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "repotrim");
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "trim_repository"));
    assert!(
        tools
            .iter()
            .any(|tool| tool["name"] == "analyze_repository_impact")
    );
    assert_eq!(responses[2]["result"]["isError"], false);
    let text = responses[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(text.contains("## README.md"));
    assert!(text.contains("## main.py"));

    let _ = fs::remove_dir_all(&dir);
}
