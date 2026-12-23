//! Build Scanner — walks Hermes-managed paths and reports:
//!
//! 1. **Plaintext secrets** — API keys, tokens, passwords matching known patterns.
//! 2. **Duplicate secrets** — the same high-entropy value appearing in ≥2 files.
//! 3. **Insecure file permissions** — any scanned file that is group- or
//!    world-readable, flagged independent of whether a secret pattern
//!    actually matched inside it.
//!
//! The scanner never modifies files itself; callers decide what to do with findings.
//! Use [`Scanner::fix_permissions`] to automatically `chmod 600` insecure-perm findings.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingType {
    PlaintextSecret,
    Duplicate,
    InsecurePerm,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanFinding {
    pub path: PathBuf,
    /// 1-based line number (0 = whole-file finding, e.g. permissions).
    pub line: usize,
    pub finding_type: FindingType,
    /// Pattern name, e.g. "aws_access_key", "github_token".
    pub pattern_name: String,
    pub severity: Severity,
    /// Redacted snippet for display — the real value is never stored.
    pub snippet: String,
}

// ---------------------------------------------------------------------------
// Secret patterns
// ---------------------------------------------------------------------------

struct SecretPattern {
    name: &'static str,
    severity: Severity,
    re: Regex,
}

fn build_patterns() -> Vec<SecretPattern> {
    let defs: &[(&str, Severity, &str)] = &[
        // Cloud providers
        ("aws_access_key", Severity::Critical, "(?i)AKIA[0-9A-Z]{16}"),
        (
            "aws_secret_key",
            Severity::Critical,
            "(?i)aws[_.@-]?secret[_.@-]?(access[_.@-]?)?key\\s*[=:]\\s*['\"]?[A-Za-z0-9/+]{40}",
        ),
        (
            "gcp_service_account",
            Severity::Critical,
            "\"type\"\\s*:\\s*\"service_account\"",
        ),
        // Auth tokens
        ("github_token", Severity::High, "gh[pousr]_[A-Za-z0-9]{36,}"),
        // Classic 36+ character tokens, and the stateless `ghs_<app id>_<JWT>`
        // format GitHub began rolling out on 2026-04-27.
        (
            "github_app_token",
            Severity::High,
            "ghs_(?:[A-Za-z0-9]{36,}|[0-9]+_[A-Za-z0-9_-]+\\.[A-Za-z0-9_-]+\\.[A-Za-z0-9_-]+)",
        ),
        (
            "anthropic_key",
            Severity::Critical,
            "sk-ant-[A-Za-z0-9_-]{40,}",
        ),
        ("openai_key", Severity::Critical, "sk-[A-Za-z0-9]{32,}"),
        (
            "stripe_secret",
            Severity::Critical,
            "sk_live_[A-Za-z0-9]{24,}",
        ),
        (
            "stripe_restricted",
            Severity::High,
            "rk_live_[A-Za-z0-9]{24,}",
        ),
        (
            "slack_token",
            Severity::High,
            "xox[baprs]-[A-Za-z0-9-]{10,}",
        ),
        (
            "discord_token",
            Severity::High,
            "[A-Za-z0-9_-]{24}[.][A-Za-z0-9_-]{6}[.][A-Za-z0-9_-]{27}",
        ),
        // JWT
        (
            "jwt_token",
            Severity::Medium,
            "eyJ[A-Za-z0-9_-]+[.]eyJ[A-Za-z0-9_-]+[.][A-Za-z0-9_-]+",
        ),
        // Generic patterns
        (
            "generic_api_key",
            Severity::Medium,
            "(?i)api[_.@-]?key\\s*[=:]\\s*['\"]?[A-Za-z0-9_-]{16,}['\"]?",
        ),
        (
            "generic_secret",
            Severity::Medium,
            "(?i)secret\\s*[=:]\\s*['\"]?[A-Za-z0-9_/+-]{16,}['\"]?",
        ),
        (
            "generic_password",
            Severity::Medium,
            "(?i)password\\s*[=:]\\s*['\"]?[^\\s'\"]{8,}['\"]?",
        ),
        (
            "private_key_header",
            Severity::Critical,
            r"-----BEGIN (RSA |EC |OPENSSH )?PRIVATE KEY-----",
        ),
        // Database URLs
        (
            "postgres_url",
            Severity::High,
            r"postgres(ql)?://[^:]+:[^@]+@",
        ),
        ("mysql_url", Severity::High, r"mysql://[^:]+:[^@]+@"),
        ("redis_url", Severity::Medium, r"redis://:?[^@]+@"),
        // Supabase
        (
            "supabase_service_key",
            Severity::Critical,
            "eyJ[A-Za-z0-9_-]{50,}[.][A-Za-z0-9_-]{50,}[.][A-Za-z0-9_-]{50,}",
        ),
    ];

    defs.iter()
        .filter_map(|(name, sev, pattern)| {
            Regex::new(pattern).ok().map(|re| SecretPattern {
                name,
                severity: sev.clone(),
                re,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Scanner
// ---------------------------------------------------------------------------

pub struct Scanner {
    patterns: Vec<SecretPattern>,
    /// Extensions we bother reading (everything else is skipped for speed).
    text_exts: Vec<&'static str>,
    /// Max file size to scan (bytes) — avoids reading huge binaries.
    max_bytes: u64,
}

impl Default for Scanner {
    fn default() -> Self {
        Self::new()
    }
}

impl Scanner {
    pub fn new() -> Self {
        Self {
            patterns: build_patterns(),
            text_exts: vec![
                "rs",
                "py",
                "ts",
                "tsx",
                "js",
                "jsx",
                "go",
                "rb",
                "sh",
                "bash",
                "zsh",
                "fish",
                "env",
                "toml",
                "yaml",
                "yml",
                "json",
                "ini",
                "cfg",
                "conf",
                "config",
                "properties",
                "md",
                "txt",
                "key",
                "pem",
                "p8",
            ],
            max_bytes: 2 * 1024 * 1024, // 2 MiB
        }
    }

    /// Scan `paths` (files or directories) and return all findings.
    pub fn scan(&self, paths: &[&Path]) -> Result<Vec<ScanFinding>> {
        let mut findings: Vec<ScanFinding> = Vec::new();

        // value → Vec<(path, line)> for duplicate detection
        let mut value_map: HashMap<String, Vec<(PathBuf, usize)>> = HashMap::new();

        for root in paths {
            for entry in WalkDir::new(root)
                .follow_links(false)
                .into_iter()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_type().is_file())
            {
                let path = entry.path().to_path_buf();

                // Skip files that are too large or not text.
                if !self.should_scan(&path) {
                    continue;
                }

                let meta =
                    std::fs::metadata(&path).with_context(|| format!("stat {}", path.display()))?;

                // ── Insecure permissions ─────────────────────────────────
                let mode = meta.permissions().mode();
                if mode & 0o044 != 0 {
                    // world-readable or group-readable
                    findings.push(ScanFinding {
                        path: path.clone(),
                        line: 0,
                        finding_type: FindingType::InsecurePerm,
                        pattern_name: format!("mode_{:o}", mode & 0o777),
                        severity: Severity::Medium,
                        snippet: format!("permissions {:o}", mode & 0o777),
                    });
                }

                // ── Secret pattern scan ──────────────────────────────────
                if meta.len() > self.max_bytes {
                    continue;
                }
                let content = match std::fs::read_to_string(&path) {
                    Ok(s) => s,
                    Err(_) => continue, // binary or encoding error
                };

                for (line_no, line) in content.lines().enumerate() {
                    for pat in &self.patterns {
                        if let Some(m) = pat.re.find(line) {
                            let raw = m.as_str().to_string();
                            let snippet = redact(&raw);

                            // Record for duplicate detection.
                            value_map
                                .entry(raw)
                                .or_default()
                                .push((path.clone(), line_no + 1));

                            findings.push(ScanFinding {
                                path: path.clone(),
                                line: line_no + 1,
                                finding_type: FindingType::PlaintextSecret,
                                pattern_name: pat.name.to_string(),
                                severity: pat.severity.clone(),
                                snippet,
                            });
                        }
                    }
                }
            }
        }

        // ── Duplicate detection ──────────────────────────────────────────
        for locations in value_map.values() {
            if locations.len() < 2 {
                continue;
            }
            let snippet = format!("same value in {} locations", locations.len());
            for (path, line) in locations {
                findings.push(ScanFinding {
                    path: path.clone(),
                    line: *line,
                    finding_type: FindingType::Duplicate,
                    pattern_name: "duplicate_secret".to_string(),
                    severity: Severity::High,
                    snippet: snippet.clone(),
                });
            }
        }

        // Sort: Critical first, then High, then path+line.
        findings.sort_by(|a, b| {
            b.severity
                .cmp(&a.severity)
                .then(a.path.cmp(&b.path))
                .then(a.line.cmp(&b.line))
        });
        Ok(findings)
    }

    /// `chmod 600` all `InsecurePerm` findings.  Returns number of files fixed.
    pub fn fix_permissions(&self, findings: &[ScanFinding]) -> Result<usize> {
        let mut fixed = 0usize;
        for f in findings {
            if f.finding_type != FindingType::InsecurePerm {
                continue;
            }
            std::fs::set_permissions(&f.path, std::fs::Permissions::from_mode(0o600))
                .with_context(|| format!("chmod 600 {}", f.path.display()))?;
            fixed += 1;
        }
        Ok(fixed)
    }

    // -----------------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------------

    fn should_scan(&self, path: &Path) -> bool {
        // Always skip .git internals.
        if path.components().any(|c| c.as_os_str() == ".git") {
            return false;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        // Suffixed dotenv files are common secret stores, but Path::extension()
        // treats the suffix (for example "local") as the extension.
        if name == ".env" || name.starts_with(".env.") {
            return true;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if ext.is_empty() {
            return name.starts_with('.');
        }
        self.text_exts.contains(&ext.as_str())
    }
}

/// Replace middle characters with `***`, keeping first 4 and last 2 chars.
fn redact(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() <= 8 {
        return "***".to_string();
    }
    let prefix: String = chars[..4].iter().collect();
    let suffix: String = chars[chars.len() - 2..].iter().collect();
    format!("{prefix}***{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn detects_openai_key() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "OPENAI_KEY=sk-abcdefghijklmnopqrstuvwxyz123456").unwrap();
        let scanner = Scanner::new();
        let findings = scanner.scan(&[f.path()]).unwrap();
        assert!(
            findings.iter().any(|f| f.pattern_name == "openai_key"),
            "expected openai_key finding"
        );
    }

    #[test]
    fn detects_both_github_app_token_formats() {
        // Assembled at runtime so the source itself holds no token-shaped text.
        let classic = format!("ghs_{}", "a1".repeat(18));
        let stateless = format!(
            "ghs_{}_{}.{}.{}",
            "123456", "eyJhbGciOiJSUzI1NiJ9", "eyJpc3MiOiIxMjM0NTYifQ", "c2lnbmF0dXJl"
        );
        for token in [classic, stateless] {
            let mut f = NamedTempFile::new().unwrap();
            writeln!(f, "GITHUB_TOKEN={token}").unwrap();
            let findings = Scanner::new().scan(&[f.path()]).unwrap();
            assert!(
                findings
                    .iter()
                    .any(|f| f.pattern_name == "github_app_token"),
                "expected github_app_token finding for {token}"
            );
        }
    }

    #[test]
    fn detects_duplicate() {
        let secret = "sk-abcdefghijklmnopqrstuvwxyz123456";
        let mut f1 = NamedTempFile::with_suffix(".env").unwrap();
        let mut f2 = NamedTempFile::with_suffix(".env").unwrap();
        writeln!(f1, "KEY={secret}").unwrap();
        writeln!(f2, "KEY={secret}").unwrap();
        let scanner = Scanner::new();
        let findings = scanner.scan(&[f1.path(), f2.path()]).unwrap();
        assert!(
            findings
                .iter()
                .any(|f| f.finding_type == FindingType::Duplicate),
            "expected duplicate finding"
        );
    }
}
