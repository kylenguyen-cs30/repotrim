//! Opt-in deep semantic checks using local language toolchains.
//!
//! Deep mode never runs by default. It requires explicit `deep` +
//! `allow_toolchain` options and only invokes typecheck/build commands that
//! focus on diagnostics; results are marked `RiskEvidence::Confirmed`.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::{Change, ImpactOptions, Risk, RiskEvidence, RiskKind, RiskSeverity, ToolRun};

struct ToolOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

enum ToolFailure {
    NotFound,
    Timeout,
    Failed(String),
}

fn run_tool(
    program: &str,
    args: &[String],
    cwd: &Path,
    timeout_secs: u64,
    envs: &[(&str, &str)],
) -> Result<ToolOutput, ToolFailure> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ToolFailure::NotFound);
        }
        Err(error) => return Err(ToolFailure::Failed(error.to_string())),
    };
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let stdout_thread = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        buffer
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stderr.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        buffer
    });

    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(_) => break None,
        }
    };
    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    match status {
        None => Err(ToolFailure::Timeout),
        Some(_) => Ok(ToolOutput { stdout, stderr }),
    }
}

fn rel_path(root: &Path, raw: &str) -> Option<String> {
    let path = Path::new(raw.trim());
    if path.as_os_str().is_empty() {
        return None;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let canonical = absolute.canonicalize().ok()?;
    canonical
        .strip_prefix(root)
        .ok()
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
}

fn make_diagnostic_risk(
    tool: &str,
    path: String,
    _line: usize,
    symbol: String,
    message: String,
) -> Risk {
    Risk {
        kind: RiskKind::DiagnosticError,
        severity: RiskSeverity::High,
        evidence: RiskEvidence::Confirmed,
        path,
        symbol,
        symbol_kind: "diagnostic".to_string(),
        message: format!("{tool} error: {message}"),
        before: None,
        after: None,
        references: Vec::new(),
    }
}

fn parse_colon_diagnostics(
    tool: &str,
    root: &Path,
    changed: &BTreeSet<String>,
    output: &str,
) -> Vec<Risk> {
    let mut risks = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let Some(marker) = line.find(": error:") else {
            continue;
        };
        let before = &line[..marker];
        let message = line[marker + ": error:".len()..].trim().to_string();
        let parts: Vec<&str> = before.rsplitn(3, ':').collect();
        let (raw_path, line_no) = if parts.len() >= 3 {
            let Ok(line_no) = parts[1].trim().parse::<usize>() else {
                continue;
            };
            (parts[2], line_no)
        } else if parts.len() == 2 {
            let Ok(line_no) = parts[0].trim().parse::<usize>() else {
                continue;
            };
            (parts[1], line_no)
        } else {
            continue;
        };
        let Some(path) = rel_path(root, raw_path) else {
            continue;
        };
        if changed.contains(&path) {
            risks.push(make_diagnostic_risk(
                tool,
                path,
                line_no,
                format!("line:{line_no}"),
                message,
            ));
        }
    }
    risks
}

fn parse_tsc_diagnostics(root: &Path, changed: &BTreeSet<String>, output: &str) -> Vec<Risk> {
    let mut risks = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let Some(marker) = line.find("): error TS") else {
            continue;
        };
        let prefix = &line[..marker];
        let Some((raw_path, location)) = prefix.rsplit_once('(') else {
            continue;
        };
        let Some((line_part, _col_part)) = location.split_once(',') else {
            continue;
        };
        let Ok(line_no) = line_part.trim().parse::<usize>() else {
            continue;
        };
        let after = line[marker + 2..].trim_start();
        let Some(rest) = after.strip_prefix("error ") else {
            continue;
        };
        let Some((code, message)) = rest.split_once(':') else {
            continue;
        };
        let Some(path) = rel_path(root, raw_path) else {
            continue;
        };
        if changed.contains(&path) {
            risks.push(make_diagnostic_risk(
                "tsc",
                path,
                line_no,
                code.trim().to_string(),
                message.trim().to_string(),
            ));
        }
    }
    risks
}

fn parse_go_diagnostics(root: &Path, changed: &BTreeSet<String>, output: &str) -> Vec<Risk> {
    let mut risks = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.splitn(4, ':').collect();
        let (raw_path, line_no, message) = match parts.as_slice() {
            [path, line_str, col_str, rest] => {
                let Ok(line_no) = line_str.trim().parse::<usize>() else {
                    continue;
                };
                if col_str.trim().parse::<usize>().is_err() {
                    continue;
                }
                (*path, line_no, rest.trim())
            }
            [path, line_str, rest] => {
                let Ok(line_no) = line_str.trim().parse::<usize>() else {
                    continue;
                };
                (*path, line_no, rest.trim())
            }
            _ => continue,
        };
        let Some(path) = rel_path(root, raw_path) else {
            continue;
        };
        if changed.contains(&path) {
            risks.push(make_diagnostic_risk(
                "go build",
                path,
                line_no,
                format!("line:{line_no}"),
                message.to_string(),
            ));
        }
    }
    risks
}

fn parse_pyright_diagnostics(root: &Path, changed: &BTreeSet<String>, output: &[u8]) -> Vec<Risk> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(output) else {
        return Vec::new();
    };
    let Some(diagnostics) = value.get("generalDiagnostics").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut risks = Vec::new();
    for diagnostic in diagnostics {
        if diagnostic.get("severity").and_then(|v| v.as_str()) != Some("error") {
            continue;
        }
        let Some(raw_file) = diagnostic.get("file").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(path) = rel_path(root, raw_file) else {
            continue;
        };
        if !changed.contains(&path) {
            continue;
        }
        let line = diagnostic
            .pointer("/range/start/line")
            .and_then(|v| v.as_u64())
            .map(|v| v as usize + 1)
            .unwrap_or(1);
        let message = diagnostic
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("pyright error")
            .to_string();
        risks.push(make_diagnostic_risk(
            "pyright",
            path,
            line,
            format!("line:{line}"),
            message,
        ));
    }
    risks
}

fn parse_cargo_diagnostics(root: &Path, changed: &BTreeSet<String>, output: &[u8]) -> Vec<Risk> {
    let mut risks = Vec::new();
    for line in String::from_utf8_lossy(output).lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if value.get("reason").and_then(|v| v.as_str()) != Some("compiler-message") {
            continue;
        }
        let Some(message_obj) = value.get("message") else {
            continue;
        };
        if message_obj.get("level").and_then(|v| v.as_str()) != Some("error") {
            continue;
        }
        let message = message_obj
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("cargo error")
            .to_string();
        let code = message_obj
            .get("code")
            .and_then(|v| v.get("code"))
            .and_then(|v| v.as_str())
            .unwrap_or("E")
            .to_string();
        let Some(spans) = message_obj.get("spans").and_then(|v| v.as_array()) else {
            continue;
        };
        for span in spans {
            if span.get("is_primary").and_then(|v| v.as_bool()) != Some(true) {
                continue;
            }
            let Some(file_name) = span.get("file_name").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(path) = rel_path(root, file_name) else {
                continue;
            };
            if !changed.contains(&path) {
                continue;
            }
            let line_no = span
                .get("line_start")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
                .unwrap_or(1);
            risks.push(make_diagnostic_risk(
                "cargo check",
                path,
                line_no,
                code.clone(),
                message.clone(),
            ));
        }
    }
    risks
}

fn parse_dotnet_diagnostics(root: &Path, changed: &BTreeSet<String>, output: &str) -> Vec<Risk> {
    let mut risks = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let Some(marker) = line.find(": error CS") else {
            continue;
        };
        let before = &line[..marker];
        let rest = &line[marker + ": error ".len()..];
        let Some((raw_path, line_str)) = before.rsplit_once('(') else {
            continue;
        };
        let line_no = line_str
            .trim_end_matches(')')
            .split(',')
            .next()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(1);
        let code = rest.split(':').next().unwrap_or("CS").to_string();
        let message = rest
            .split_once(':')
            .map(|(_, m)| m.trim().to_string())
            .unwrap_or_else(|| rest.to_string());
        if let Some(path) = rel_path(root, raw_path)
            && changed.contains(&path)
        {
            risks.push(make_diagnostic_risk(
                "dotnet build",
                path,
                line_no,
                code,
                message,
            ));
        }
    }
    risks
}

fn changed_paths(changes: &[Change]) -> BTreeSet<String> {
    changes
        .iter()
        .filter_map(|change| change.new_path.clone())
        .collect()
}

fn has_ext(changed: &BTreeSet<String>, extensions: &[&str]) -> bool {
    changed.iter().any(|path| {
        Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                let lower = ext.to_ascii_lowercase();
                extensions.iter().any(|candidate| *candidate == lower)
            })
    })
}

fn push_run(runs: &mut Vec<ToolRun>, tool: &str, status: &str, message: Option<String>) {
    runs.push(ToolRun {
        tool: tool.to_string(),
        status: status.to_string(),
        message,
    });
}

pub(crate) fn run_deep_checks(
    root: &Path,
    changes: &[Change],
    options: &ImpactOptions,
    runs: &mut Vec<ToolRun>,
    warnings: &mut Vec<String>,
) -> Vec<Risk> {
    let changed = changed_paths(changes);
    let mut risks = Vec::new();

    if has_ext(&changed, &["ts", "tsx", "js", "jsx", "mjs", "cjs"])
        && (root.join("tsconfig.json").is_file() || root.join("jsconfig.json").is_file())
    {
        let tsc = if root.join("node_modules/.bin/tsc").is_file() {
            root.join("node_modules/.bin/tsc")
                .to_string_lossy()
                .to_string()
        } else {
            "tsc".to_string()
        };
        let args = vec![
            "--noEmit".to_string(),
            "--pretty".to_string(),
            "false".to_string(),
        ];
        match run_tool(&tsc, &args, root, options.tool_timeout_secs, &[]) {
            Ok(output) => {
                let text = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                let found = parse_tsc_diagnostics(root, &changed, &text);
                push_run(
                    runs,
                    "tsc",
                    "ran",
                    Some(format!("{} diagnostic(s)", found.len())),
                );
                risks.extend(found);
            }
            Err(ToolFailure::NotFound) => {
                push_run(runs, "tsc", "skipped", Some("tsc not found".to_string()));
                warnings.push("deep: tsc not found; skipped TypeScript check".to_string());
            }
            Err(ToolFailure::Timeout) => {
                push_run(runs, "tsc", "timeout", None);
                warnings.push("deep: tsc timed out".to_string());
            }
            Err(ToolFailure::Failed(error)) => {
                push_run(runs, "tsc", "error", Some(error.clone()));
                warnings.push(format!("deep: tsc failed: {error}"));
            }
        }
    }

    if has_ext(&changed, &["py"]) {
        let pyright = run_tool(
            "pyright",
            &["--outputjson".to_string()],
            root,
            options.tool_timeout_secs,
            &[],
        );
        match pyright {
            Ok(output) => {
                let found = parse_pyright_diagnostics(root, &changed, &output.stdout);
                push_run(
                    runs,
                    "pyright",
                    "ran",
                    Some(format!("{} diagnostic(s)", found.len())),
                );
                risks.extend(found);
            }
            Err(ToolFailure::NotFound) => {
                push_run(
                    runs,
                    "pyright",
                    "skipped",
                    Some("pyright not found".to_string()),
                );
                warnings.push("deep: pyright not found; skipped Python check".to_string());
            }
            Err(ToolFailure::Timeout) => {
                push_run(runs, "pyright", "timeout", None);
                warnings.push("deep: pyright timed out".to_string());
            }
            Err(ToolFailure::Failed(error)) => {
                push_run(runs, "pyright", "error", Some(error.clone()));
                warnings.push(format!("deep: pyright failed: {error}"));
            }
        }
    }

    if has_ext(&changed, &["go"]) && root.join("go.mod").is_file() {
        let args = vec!["build".to_string(), "./...".to_string()];
        let envs = [
            ("GOPROXY", "off"),
            ("GOSUMDB", "off"),
            ("GOFLAGS", "-mod=readonly"),
        ];
        match run_tool("go", &args, root, options.tool_timeout_secs, &envs) {
            Ok(output) => {
                let text = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                let found = parse_go_diagnostics(root, &changed, &text);
                push_run(
                    runs,
                    "go build",
                    "ran",
                    Some(format!("{} diagnostic(s)", found.len())),
                );
                risks.extend(found);
            }
            Err(ToolFailure::NotFound) => {
                push_run(
                    runs,
                    "go build",
                    "skipped",
                    Some("go not found".to_string()),
                );
                warnings.push("deep: go not found; skipped Go check".to_string());
            }
            Err(ToolFailure::Timeout) => {
                push_run(runs, "go build", "timeout", None);
                warnings.push("deep: go build timed out".to_string());
            }
            Err(ToolFailure::Failed(error)) => {
                push_run(runs, "go build", "error", Some(error.clone()));
                warnings.push(format!("deep: go build failed: {error}"));
            }
        }
    }

    if has_ext(&changed, &["rs"]) && root.join("Cargo.toml").is_file() {
        let args = vec![
            "check".to_string(),
            "--quiet".to_string(),
            "--message-format=json".to_string(),
        ];
        let envs = [("CARGO_NET_OFFLINE", "true"), ("CARGO_TERM_COLOR", "never")];
        match run_tool(
            "cargo",
            &args,
            root,
            options.tool_timeout_secs.max(120),
            &envs,
        ) {
            Ok(output) => {
                let found = parse_cargo_diagnostics(root, &changed, &output.stdout);
                push_run(
                    runs,
                    "cargo check",
                    "ran",
                    Some(format!("{} diagnostic(s)", found.len())),
                );
                risks.extend(found);
            }
            Err(ToolFailure::NotFound) => {
                push_run(
                    runs,
                    "cargo check",
                    "skipped",
                    Some("cargo not found".to_string()),
                );
                warnings.push("deep: cargo not found; skipped Rust check".to_string());
            }
            Err(ToolFailure::Timeout) => {
                push_run(runs, "cargo check", "timeout", None);
                warnings.push("deep: cargo check timed out".to_string());
            }
            Err(ToolFailure::Failed(error)) => {
                push_run(runs, "cargo check", "error", Some(error.clone()));
                warnings.push(format!("deep: cargo check failed: {error}"));
            }
        }
    }

    if has_ext(&changed, &["java"]) {
        let files: Vec<String> = changed
            .iter()
            .filter(|path| path.ends_with(".java"))
            .cloned()
            .collect();
        let out_dir = std::env::temp_dir().join(format!(
            "repotrim-javac-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::create_dir_all(&out_dir);
        let mut args = vec![
            "-proc:none".to_string(),
            "-d".to_string(),
            out_dir.to_string_lossy().to_string(),
        ];
        args.extend(files);
        match run_tool("javac", &args, root, options.tool_timeout_secs, &[]) {
            Ok(output) => {
                let text = String::from_utf8_lossy(&output.stderr).to_string();
                let found = parse_colon_diagnostics("javac", root, &changed, &text);
                push_run(
                    runs,
                    "javac",
                    "ran",
                    Some(format!("{} diagnostic(s)", found.len())),
                );
                risks.extend(found);
            }
            Err(ToolFailure::NotFound) => {
                push_run(
                    runs,
                    "javac",
                    "skipped",
                    Some("javac not found".to_string()),
                );
                warnings.push("deep: javac not found; skipped Java check".to_string());
            }
            Err(ToolFailure::Timeout) => {
                push_run(runs, "javac", "timeout", None);
                warnings.push("deep: javac timed out".to_string());
            }
            Err(ToolFailure::Failed(error)) => {
                push_run(runs, "javac", "error", Some(error.clone()));
                warnings.push(format!("deep: javac failed: {error}"));
            }
        }
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    if has_ext(&changed, &["cs"]) {
        let has_project = std::fs::read_dir(root)
            .map(|entries| {
                entries.filter_map(Result::ok).any(|entry| {
                    entry
                        .path()
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| matches!(ext, "csproj" | "sln"))
                })
            })
            .unwrap_or(false);
        if has_project {
            let args = vec![
                "build".to_string(),
                "-nologo".to_string(),
                "-v:q".to_string(),
                "--no-restore".to_string(),
            ];
            match run_tool(
                "dotnet",
                &args,
                root,
                options.tool_timeout_secs.max(120),
                &[],
            ) {
                Ok(output) => {
                    let text = format!(
                        "{}\n{}",
                        String::from_utf8_lossy(&output.stdout),
                        String::from_utf8_lossy(&output.stderr)
                    );
                    let found = parse_dotnet_diagnostics(root, &changed, &text);
                    push_run(
                        runs,
                        "dotnet build",
                        "ran",
                        Some(format!("{} diagnostic(s)", found.len())),
                    );
                    risks.extend(found);
                }
                Err(ToolFailure::NotFound) => {
                    push_run(
                        runs,
                        "dotnet build",
                        "skipped",
                        Some("dotnet not found".to_string()),
                    );
                }
                Err(ToolFailure::Timeout) => {
                    push_run(runs, "dotnet build", "timeout", None);
                    warnings.push("deep: dotnet build timed out".to_string());
                }
                Err(ToolFailure::Failed(error)) => {
                    push_run(runs, "dotnet build", "error", Some(error.clone()));
                    warnings.push(format!("deep: dotnet build failed: {error}"));
                }
            }
        }
    }

    for path in changed.iter().filter(|path| {
        path.ends_with(".c")
            || path.ends_with(".cc")
            || path.ends_with(".cpp")
            || path.ends_with(".cxx")
    }) {
        let is_cpp = !path.ends_with(".c");
        let compiler = if is_cpp { "clang++" } else { "clang" };
        let args = vec!["-fsyntax-only".to_string(), path.clone()];
        match run_tool(compiler, &args, root, options.tool_timeout_secs, &[]) {
            Ok(output) => {
                let text = String::from_utf8_lossy(&output.stderr).to_string();
                let found = parse_colon_diagnostics(compiler, root, &changed, &text);
                let tool = format!("{compiler} -fsyntax-only");
                push_run(
                    runs,
                    &tool,
                    "ran",
                    Some(format!("{} diagnostic(s)", found.len())),
                );
                risks.extend(found);
            }
            Err(ToolFailure::NotFound) => {
                push_run(
                    runs,
                    compiler,
                    "skipped",
                    Some(format!("{compiler} not found")),
                );
                warnings.push(format!("deep: {compiler} not found; skipped C/C++ check"));
                break;
            }
            Err(ToolFailure::Timeout) => {
                push_run(runs, compiler, "timeout", None);
                warnings.push(format!("deep: {compiler} timed out"));
            }
            Err(ToolFailure::Failed(error)) => {
                push_run(runs, compiler, "error", Some(error.clone()));
                warnings.push(format!("deep: {compiler} failed: {error}"));
            }
        }
    }

    // Deduplicate identical diagnostics deterministically.
    let mut seen = BTreeSet::new();
    risks
        .retain(|risk| seen.insert((risk.path.clone(), risk.symbol.clone(), risk.message.clone())));
    risks.sort_by(|a, b| {
        (a.path.as_str(), a.symbol.as_str(), a.message.as_str()).cmp(&(
            b.path.as_str(),
            b.symbol.as_str(),
            b.message.as_str(),
        ))
    });
    risks
}
