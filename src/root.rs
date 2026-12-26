use std::fs;
use std::path::{Path, PathBuf};

/// Walk ancestors of `path` for a repository-root marker.
///
/// A directory is a repo root when it contains `.git` (directory or file) or a
/// common project manifest (`package.json`, `pyproject.toml`, `Cargo.toml`,
/// `go.mod`, `pom.xml`, `CMakeLists.txt`, and similar). The nearest ancestor
/// wins, so a nested package is its own root inside a larger git repository.
pub fn find_repo_root(path: &Path) -> Option<PathBuf> {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let start = if canonical.is_dir() {
        canonical.as_path()
    } else {
        canonical.parent()?
    };

    for dir in start.ancestors() {
        if has_root_marker(dir) {
            return Some(dir.to_path_buf());
        }
    }
    None
}

fn has_root_marker(dir: &Path) -> bool {
    const MARKERS: &[&str] = &[
        ".git",
        "package.json",
        "pyproject.toml",
        "setup.py",
        "requirements.txt",
        "Cargo.toml",
        "go.mod",
        "go.work",
        "pom.xml",
        "build.gradle",
        "build.gradle.kts",
        "build.sbt",
        "CMakeLists.txt",
        "Makefile",
    ];
    if MARKERS.iter().any(|marker| dir.join(marker).exists()) {
        return true;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.filter_map(Result::ok).any(|entry| {
        let path = entry.path();
        path.is_file()
            && matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("csproj" | "sln" | "fsproj" | "vbproj")
            )
    })
}

/// One `compilerOptions.paths` entry, e.g. `"@/*" -> ["./*"]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathAlias {
    pub pattern: String,
    pub targets: Vec<String>,
}

/// The TypeScript path-mapping settings needed to resolve local aliases.
#[derive(Debug, Clone, Default)]
pub struct TsConfig {
    /// Directory containing `tsconfig.json` (the canonical repo root).
    pub config_dir: PathBuf,
    /// Resolved `compilerOptions.baseUrl`, if present.
    pub base_url: Option<PathBuf>,
    /// `compilerOptions.paths` entries.
    pub paths: Vec<PathAlias>,
}

impl TsConfig {
    /// Load `<repo_root>/tsconfig.json` if it exists. Missing or unreadable
    /// configs produce an empty config rooted at `repo_root`.
    pub fn load(repo_root: &Path) -> Self {
        let config_dir = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
        let config_path = config_dir.join("tsconfig.json");
        let Ok(raw) = fs::read_to_string(&config_path) else {
            return Self {
                config_dir,
                ..Self::default()
            };
        };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&strip_jsonc(&raw)) else {
            return Self {
                config_dir,
                ..Self::default()
            };
        };

        let compiler_options = json.get("compilerOptions");
        let base_url = compiler_options
            .and_then(|opts| opts.get("baseUrl"))
            .and_then(|v| v.as_str())
            .map(|base| {
                let joined = config_dir.join(base);
                fs::canonicalize(&joined).unwrap_or(joined)
            });

        let mut paths = Vec::new();
        if let Some(map) = compiler_options
            .and_then(|opts| opts.get("paths"))
            .and_then(|v| v.as_object())
        {
            for (pattern, value) in map {
                let targets = value
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_owned))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                if !targets.is_empty() {
                    paths.push(PathAlias {
                        pattern: pattern.clone(),
                        targets,
                    });
                }
            }
        }

        Self {
            config_dir,
            base_url,
            paths,
        }
    }

    /// Base directory that `paths` targets are relative to.
    fn alias_base(&self) -> &Path {
        self.base_url.as_deref().unwrap_or(&self.config_dir)
    }

    /// Return the candidate filesystem paths for a non-relative specifier,
    /// ordered by alias specificity (most specific pattern first, longest
    /// prefix before `*`), then `baseUrl` if configured.
    pub fn candidate_paths(&self, specifier: &str) -> Vec<PathBuf> {
        let mut matched: Vec<(usize, usize, PathBuf)> = Vec::new();

        for (index, alias) in self.paths.iter().enumerate() {
            let Some((specificity, wildcard)) = match_alias(&alias.pattern, specifier) else {
                continue;
            };
            for target in &alias.targets {
                let replaced = match wildcard {
                    Some(value) => target.replacen('*', value, 1),
                    None => target.clone(),
                };
                matched.push((specificity, index, self.alias_base().join(replaced)));
            }
        }

        matched.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

        let mut candidates: Vec<PathBuf> = matched.into_iter().map(|(_, _, p)| p).collect();
        if let Some(base_url) = &self.base_url {
            candidates.push(base_url.join(specifier));
        }
        candidates
    }
}

/// Match a `paths` pattern against a specifier. Returns the pattern's
/// specificity (characters before `*`, or the full pattern for an exact match)
/// and the captured wildcard, if any.
fn match_alias<'a>(pattern: &str, specifier: &'a str) -> Option<(usize, Option<&'a str>)> {
    if let Some(star) = pattern.find('*') {
        let prefix = &pattern[..star];
        let suffix = &pattern[star + 1..];
        if specifier.len() < prefix.len() + suffix.len() {
            return None;
        }
        if specifier.starts_with(prefix) && specifier.ends_with(suffix) {
            let end = specifier.len() - suffix.len();
            return Some((prefix.len(), Some(&specifier[prefix.len()..end])));
        }
        None
    } else if pattern == specifier {
        Some((pattern.len(), None))
    } else {
        None
    }
}

/// Strip `//` and `/* */` comments and trailing commas from JSONC so
/// `serde_json` can parse real-world `tsconfig.json` files.
fn strip_jsonc(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut without_comments = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < chars.len() {
        let c = chars[i];
        if in_string {
            without_comments.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if c == '"' {
            in_string = true;
            without_comments.push(c);
            i += 1;
        } else if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                if chars[i] == '\n' {
                    without_comments.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(chars.len());
        } else {
            without_comments.push(c);
            i += 1;
        }
    }

    // Second pass: drop commas directly before `}` or `]` (ignoring whitespace).
    let chars: Vec<char> = without_comments.chars().collect();
    let mut out = String::with_capacity(without_comments.len());
    let mut in_string = false;
    let mut escaped = false;
    for (idx, &c) in chars.iter().enumerate() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        if c == '"' {
            in_string = true;
            out.push(c);
            continue;
        }
        if c == ',' {
            let mut j = idx + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && (chars[j] == '}' || chars[j] == ']') {
                continue;
            }
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_comments_and_trailing_commas() {
        let raw = r#"{
            // line comment
            "compilerOptions": {
                /* block
                   comment */
                "baseUrl": ".",
                "paths": {
                    "@/*": ["./*"],
                },
            },
        }"#;
        let value: serde_json::Value = serde_json::from_str(&strip_jsonc(raw)).unwrap();
        assert_eq!(value["compilerOptions"]["baseUrl"], ".");
        assert_eq!(value["compilerOptions"]["paths"]["@/*"][0], "./*");
    }

    #[test]
    fn matches_wildcard_and_exact_aliases() {
        assert_eq!(
            match_alias("@/*", "@/app/lib/axios"),
            Some((2, Some("app/lib/axios")))
        );
        assert_eq!(match_alias("~exact", "~exact"), Some((6, None)));
        assert_eq!(match_alias("@/*", "react"), None);
    }

    #[test]
    fn candidate_paths_prefers_longest_alias_prefix() {
        let config = TsConfig {
            config_dir: PathBuf::from("/repo"),
            base_url: None,
            paths: vec![
                PathAlias {
                    pattern: "@/*".into(),
                    targets: vec!["./*".into()],
                },
                PathAlias {
                    pattern: "@/components/*".into(),
                    targets: vec!["./src/components/*".into()],
                },
            ],
        };
        let candidates = config.candidate_paths("@/components/Button");
        assert_eq!(candidates[0], PathBuf::from("/repo/src/components/Button"));
        assert_eq!(candidates[1], PathBuf::from("/repo/components/Button"));
    }
}
