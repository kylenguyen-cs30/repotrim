//! Opt-in deep semantic checks using local language toolchains.
//!
//! Deep mode never runs by default. It requires explicit `deep` +
//! `allow_toolchain` options and only invokes typecheck/build commands that
//! focus on diagnostics; results are marked `RiskEvidence::Confirmed`.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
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
    command.env_clear();
    for (key, value) in std::env::vars() {
        if !is_sensitive_env(&key) {
            command.env(key, value);
        }
    }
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

fn is_sensitive_env(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    [
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "API_KEY",
        "AUTH",
        "ANTHROPIC",
        "OPENAI",
        "STRIPE",
        "AWS_",
        "GITHUB_",
        "SSH_AUTH_SOCK",
        "KEYCHAIN",
    ]
    .iter()
    .any(|needle| upper.contains(needle))
}

struct CompileEntry {
    directory: PathBuf,
    arguments: Vec<String>,
}

fn load_compile_commands(root: &Path) -> Vec<CompileEntry> {
    let mut entries = Vec::new();
    let mut candidates = vec![root.join("compile_commands.json")];
    if let Ok(read_dir) = std::fs::read_dir(root) {
        let mut builds: Vec<PathBuf> = read_dir
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        builds.sort();
        for dir in builds {
            let candidate = dir.join("compile_commands.json");
            if candidate.is_file() {
                candidates.push(candidate);
            }
        }
    }
    for candidate in candidates {
        let Ok(content) = std::fs::read_to_string(&candidate) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&content) else {
            continue;
        };
        let Some(items) = value.as_array() else {
            continue;
        };
        let base = candidate
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| root.to_path_buf());
        for item in items {
            let directory = item
                .get("directory")
                .and_then(|v| v.as_str())
                .map(|dir| {
                    let path = Path::new(dir);
                    if path.is_absolute() {
                        path.to_path_buf()
                    } else {
                        base.join(path)
                    }
                })
                .unwrap_or_else(|| base.clone());
            let arguments = if let Some(args) = item.get("arguments").and_then(|v| v.as_array()) {
                args.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect::<Vec<_>>()
            } else if let Some(command) = item.get("command").and_then(|v| v.as_str()) {
                shell_split(command)
            } else {
                Vec::new()
            };
            if !arguments.is_empty() {
                entries.push(CompileEntry {
                    directory,
                    arguments,
                });
            }
        }
    }
    entries
}

fn shell_split(command: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in command.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                args.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

fn compile_args_for(
    entries: &[CompileEntry],
    root: &Path,
    relative: &str,
) -> Option<(PathBuf, String, Vec<String>)> {
    let target = root.join(relative).canonicalize().ok()?;
    for entry in entries {
        let mut matched = entry.arguments.iter().skip(1).any(|arg| {
            let path = Path::new(arg);
            let candidate = if path.is_absolute() {
                path.to_path_buf()
            } else {
                entry.directory.join(path)
            };
            candidate.canonicalize().ok().as_ref() == Some(&target)
        });
        if !matched {
            // `file` is not stored, so also try the entry directory + relative path.
            matched = entry.directory.join(relative).canonicalize().ok().as_ref() == Some(&target);
        }
        if !matched {
            continue;
        }
        let program = entry.arguments[0].clone();
        let mut args = Vec::new();
        let mut skip_next = false;
        for arg in entry.arguments.iter().skip(1) {
            if skip_next {
                skip_next = false;
                continue;
            }
            if arg == "-c" || arg == "-S" || arg == "-E" || arg == "-M" {
                continue;
            }
            if arg == "-o" {
                skip_next = true;
                continue;
            }
            if arg.starts_with("-o") && arg.len() > 2 {
                continue;
            }
            args.push(arg.clone());
        }
        args.push("-fsyntax-only".to_string());
        return Some((entry.directory.clone(), program, args));
    }
    None
}

fn rel_path(root: &Path, raw: &str) -> Option<String> {
    rel_path_from(root, root, raw)
}

fn rel_path_from(base: &Path, root: &Path, raw: &str) -> Option<String> {
    let path = Path::new(raw.trim());
    if path.as_os_str().is_empty() {
        return None;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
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
    parse_colon_diagnostics_from(tool, root, root, changed, output)
}

fn parse_colon_diagnostics_from(
    tool: &str,
    base: &Path,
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
        let Some(path) = rel_path_from(base, root, raw_path) else {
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

fn parse_mypy_diagnostics(root: &Path, changed: &BTreeSet<String>, output: &str) -> Vec<Risk> {
    parse_colon_diagnostics("mypy", root, changed, output)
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
        let mut handled_python = false;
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
                handled_python = true;
            }
            Err(ToolFailure::NotFound) => {
                push_run(
                    runs,
                    "pyright",
                    "skipped",
                    Some("pyright not found".to_string()),
                );
            }
            Err(ToolFailure::Timeout) => {
                push_run(runs, "pyright", "timeout", None);
                warnings.push("deep: pyright timed out".to_string());
                handled_python = true;
            }
            Err(ToolFailure::Failed(error)) => {
                push_run(runs, "pyright", "error", Some(error.clone()));
                warnings.push(format!("deep: pyright failed: {error}"));
            }
        }
        if !handled_python {
            let files: Vec<String> = changed
                .iter()
                .filter(|path| path.ends_with(".py"))
                .cloned()
                .collect();
            let mut args = vec![
                "--no-color-output".to_string(),
                "--show-error-codes".to_string(),
                "--no-error-summary".to_string(),
            ];
            args.extend(files);
            match run_tool("mypy", &args, root, options.tool_timeout_secs, &[]) {
                Ok(output) => {
                    let text = format!(
                        "{}\n{}",
                        String::from_utf8_lossy(&output.stdout),
                        String::from_utf8_lossy(&output.stderr)
                    );
                    let found = parse_mypy_diagnostics(root, &changed, &text);
                    push_run(
                        runs,
                        "mypy",
                        "ran",
                        Some(format!("{} diagnostic(s)", found.len())),
                    );
                    risks.extend(found);
                }
                Err(ToolFailure::NotFound) => {
                    push_run(runs, "mypy", "skipped", Some("mypy not found".to_string()));
                    warnings.push(
                        "deep: neither pyright nor mypy found; skipped Python check".to_string(),
                    );
                }
                Err(ToolFailure::Timeout) => {
                    push_run(runs, "mypy", "timeout", None);
                    warnings.push("deep: mypy timed out".to_string());
                }
                Err(ToolFailure::Failed(error)) => {
                    push_run(runs, "mypy", "error", Some(error.clone()));
                    warnings.push(format!("deep: mypy failed: {error}"));
                }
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
        let has_build_config = root.join("pom.xml").is_file()
            || root.join("build.gradle").is_file()
            || root.join("build.gradle.kts").is_file();
        let classpath_dirs: Vec<String> = [
            "target/classes",
            "target/test-classes",
            "build/classes/java/main",
            "build/classes/java/test",
        ]
        .iter()
        .map(|dir| root.join(dir))
        .filter(|dir| dir.is_dir())
        .map(|dir| dir.to_string_lossy().to_string())
        .collect();
        if has_build_config && classpath_dirs.is_empty() {
            push_run(
                runs,
                "javac",
                "skipped",
                Some("build config present but no compiled classpath directory yet".to_string()),
            );
            warnings.push(
                "deep: Java build config found without compiled classes; skipping bare javac to avoid classpath false positives".to_string(),
            );
        } else {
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
            if !classpath_dirs.is_empty() {
                args.push("-cp".to_string());
                args.push(classpath_dirs.join(std::path::MAIN_SEPARATOR_STR));
            }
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

    let c_paths: Vec<String> = changed
        .iter()
        .filter(|path| {
            path.ends_with(".c")
                || path.ends_with(".cc")
                || path.ends_with(".cpp")
                || path.ends_with(".cxx")
        })
        .cloned()
        .collect();
    if !c_paths.is_empty() {
        let compile_entries = load_compile_commands(root);
        if compile_entries.is_empty() {
            push_run(
                runs,
                "clang",
                "skipped",
                Some("compile_commands.json not found".to_string()),
            );
            warnings.push(
                "deep: no compile_commands.json found; skipped C/C++ syntax checks to avoid include-path false positives".to_string(),
            );
        } else {
            for path in &c_paths {
                let Some((directory, program, args)) =
                    compile_args_for(&compile_entries, root, path)
                else {
                    warnings.push(format!(
                        "deep: no compile_commands.json entry for {path}; skipped"
                    ));
                    continue;
                };
                match run_tool(&program, &args, &directory, options.tool_timeout_secs, &[]) {
                    Ok(output) => {
                        let text = format!(
                            "{}\n{}",
                            String::from_utf8_lossy(&output.stdout),
                            String::from_utf8_lossy(&output.stderr)
                        );
                        let found = parse_colon_diagnostics_from(
                            &program, &directory, root, &changed, &text,
                        );
                        push_run(
                            runs,
                            &program,
                            "ran",
                            Some(format!("{} diagnostic(s)", found.len())),
                        );
                        risks.extend(found);
                    }
                    Err(ToolFailure::NotFound) => {
                        push_run(
                            runs,
                            &program,
                            "skipped",
                            Some(format!("{program} not found")),
                        );
                        warnings.push(format!("deep: {program} not found; skipped C/C++ check"));
                        break;
                    }
                    Err(ToolFailure::Timeout) => {
                        push_run(runs, &program, "timeout", None);
                        warnings.push(format!("deep: {program} timed out"));
                    }
                    Err(ToolFailure::Failed(error)) => {
                        push_run(runs, &program, "error", Some(error.clone()));
                        warnings.push(format!("deep: {program} failed: {error}"));
                    }
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_sensitive_environment_variables() {
        assert!(is_sensitive_env("ANTHROPIC_API_KEY"));
        assert!(is_sensitive_env("GITHUB_TOKEN"));
        assert!(is_sensitive_env("AWS_SECRET_ACCESS_KEY"));
        assert!(is_sensitive_env("STRIPE_SECRET_KEY"));
        assert!(!is_sensitive_env("PATH"));
        assert!(!is_sensitive_env("CARGO_HOME"));
    }

    #[test]
    fn parses_mypy_style_diagnostics() {
        let dir = std::env::temp_dir().join(format!("repotrim-mypy-parse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("app.py"), "x: int = 1\n").unwrap();
        let root = dir.canonicalize().unwrap();
        let changed: BTreeSet<String> = ["app.py".to_string()].into_iter().collect();
        let risks = parse_mypy_diagnostics(
            &root,
            &changed,
            "app.py:1: error: Incompatible types in assignment [assignment]\n",
        );
        assert_eq!(risks.len(), 1);
        assert_eq!(risks[0].path, "app.py");
        assert_eq!(risks[0].evidence, RiskEvidence::Confirmed);
        assert!(risks[0].message.contains("Incompatible types"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn splits_compile_command_quotes() {
        let parts = shell_split("clang -I\"my include\" -DNAME='a b' -c main.c");
        assert_eq!(
            parts,
            vec!["clang", "-Imy include", "-DNAME=a b", "-c", "main.c"]
        );
    }
}
