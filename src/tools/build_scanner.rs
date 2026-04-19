//! Build Scanner — static analysis for plaintext secrets, duplicate files, and insecure permissions.
//!
//! Three independent passes over a directory tree:
//!
//! 1. **Secret scan** — regex patterns for API keys, tokens, passwords, connection strings.
//! 2. **Duplicate detection** — SHA-256 content hash groups; identical content reported once.
//! 3. **Permission audit** (Unix only) — world-writable files, weak private-key modes, `.env`
//!    files readable by group or world.
//!
//! # Usage
//! ```no_run
//! use hyper_stigmergy::tools::build_scanner::{scan_dir, ScanOptions, ScanReport};
//! let report = scan_dir("/path/to/project", &ScanOptions::default()).unwrap();
//! report.print_summary();
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use regex::Regex;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

// ─── Secret patterns ────────────────────────────────────────────────────────

/// A compiled secret-detection rule.
struct SecretPattern {
    name: &'static str,
    re: Regex,
}

fn build_patterns() -> Vec<SecretPattern> {
    // Each pattern is named + compiled once.
    // We keep capture groups minimal and prefer non-capturing groups for speed.
    let raw: &[(&str, &str)] = &[
        // Generic API key assignment  (api_key = "xxx", API_KEY: 'xxx')
        ("generic_api_key",
         r#"(?i)\bapi[_\-]?key\s*[:=]\s*['"]?([A-Za-z0-9_\-]{20,})"#),
        // OpenAI  sk-…
        ("openai_key",
         r#"\bsk-[A-Za-z0-9]{32,}"#),
        // Anthropic  sk-ant-…
        ("anthropic_key",
         r#"\bsk-ant-[A-Za-z0-9\-_]{32,}"#),
        // GitHub personal access token (classic)
        ("github_pat",
         r#"\bghp_[A-Za-z0-9]{36}"#),
        // GitHub fine-grained PAT
        ("github_fine_grained_pat",
         r#"\bgithub_pat_[A-Za-z0-9_]{82}"#),
        // Slack bot token
        ("slack_bot_token",
         r#"\bxoxb-[0-9A-Za-z\-]{30,}"#),
        // Slack user token
        ("slack_user_token",
         r#"\bxoxp-[0-9A-Za-z\-]{30,}"#),
        // AWS access key ID
        ("aws_access_key_id",
         r#"\b(AKIA|ASIA|AROA|AIDA)[A-Z0-9]{16}\b"#),
        // Stripe secret key
        ("stripe_secret_key",
         r#"\bsk_live_[0-9a-zA-Z]{24,}"#),
        // Stripe test key (lower priority but still a leak)
        ("stripe_test_key",
         r#"\bsk_test_[0-9a-zA-Z]{24,}"#),
        // Generic password assignment  (password = "xxx", PASSWORD: 'xxx')
        ("plaintext_password",
         r#"(?i)\bpassword\s*[:=]\s*['"]?([^\s'"]{8,})"#),
        // Generic secret assignment
        ("plaintext_secret",
         r#"(?i)\bsecret\s*[:=]\s*['"]?([A-Za-z0-9_\-+/=]{8,})"#),
        // Bearer token in source
        ("bearer_token",
         r#"(?i)\bbearer\s+([A-Za-z0-9\-._~+/]+=*)"#),
        // Database connection string with embedded credentials
        ("db_conn_string",
         r#"(?i)(postgres|mysql|mongodb|redis)://[^:@\s]+:[^@\s]+@"#),
        // Private key PEM header in a non-.pem/.key file
        ("pem_private_key",
         r#"-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----"#),
        // Generic token assignment
        ("generic_token",
         r#"(?i)\btoken\s*[:=]\s*['"]?([A-Za-z0-9_\-\.]{20,})"#),
        // Supabase service role (typically a JWT, long string)
        ("supabase_service_role",
         r#"(?i)service_?role\s*[:=]\s*['"]?([A-Za-z0-9_\-\.]{60,})"#),
    ];

    raw.iter()
        .filter_map(|(name, pattern)| {
            Regex::new(pattern)
                .map(|re| SecretPattern { name, re })
                .map_err(|e| {
                    tracing::warn!(target: "hsm.build_scanner", "bad pattern {name}: {e}");
                })
                .ok()
        })
        .collect()
}

// ─── Public types ────────────────────────────────────────────────────────────

/// One secret hit (line-level).
#[derive(Debug, Clone)]
pub struct SecretHit {
    pub path: PathBuf,
    /// 1-based line number.
    pub line: usize,
    /// Name of the matching rule.
    pub pattern_name: &'static str,
    /// The matched text, truncated and masked after 6 visible chars.
    pub masked: String,
}

/// A group of files whose content is byte-for-byte identical.
#[derive(Debug, Clone)]
pub struct DuplicateGroup {
    /// SHA-256 hex of the shared content.
    pub content_hash: String,
    /// File size in bytes.
    pub size: u64,
    pub paths: Vec<PathBuf>,
}

/// One file with insecure permission bits (Unix).
#[derive(Debug, Clone)]
pub struct PermIssue {
    pub path: PathBuf,
    /// Raw Unix mode (lower 12 bits).
    pub mode: u32,
    pub reason: &'static str,
}

/// Aggregated output of a single [`scan_dir`] run.
#[derive(Debug, Default)]
pub struct ScanReport {
    pub secret_hits: Vec<SecretHit>,
    pub duplicate_groups: Vec<DuplicateGroup>,
    pub perm_issues: Vec<PermIssue>,
}

impl ScanReport {
    /// Returns `true` if no issues were found.
    pub fn is_clean(&self) -> bool {
        self.secret_hits.is_empty()
            && self.duplicate_groups.is_empty()
            && self.perm_issues.is_empty()
    }

    /// Human-readable summary to stderr-style output.
    pub fn print_summary(&self) {
        println!(
            "[build_scanner] secrets={} duplicates={} perm_issues={}",
            self.secret_hits.len(),
            self.duplicate_groups.len(),
            self.perm_issues.len()
        );

        for h in &self.secret_hits {
            println!(
                "  SECRET  {}:{} ({}) {}",
                h.path.display(),
                h.line,
                h.pattern_name,
                h.masked
            );
        }
        for g in &self.duplicate_groups {
            println!(
                "  DUPLICATE sha256={} size={} ({} files)",
                &g.content_hash[..16],
                g.size,
                g.paths.len()
            );
            for p in &g.paths {
                println!("    {}", p.display());
            }
        }
        for i in &self.perm_issues {
            println!(
                "  PERM  {:o}  {}  ({})",
                i.mode,
                i.path.display(),
                i.reason
            );
        }
    }
}

/// Tuning knobs passed to [`scan_dir`].
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// File extensions to scan for secrets. Empty means all text files.
    pub text_extensions: Vec<&'static str>,
    /// Directories to skip entirely (e.g. `.git`, `target`, `node_modules`).
    pub skip_dirs: Vec<&'static str>,
    /// Max file size (bytes) to scan for secrets. Larger files are skipped.
    pub max_scan_bytes: u64,
    /// Whether to check Unix permission bits.
    pub check_permissions: bool,
    /// Whether to detect duplicate files.
    pub check_duplicates: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            text_extensions: vec![
                "rs", "py", "js", "ts", "tsx", "jsx", "go", "java", "kt",
                "rb", "php", "cs", "cpp", "c", "h", "sh", "bash", "zsh",
                "env", "toml", "yaml", "yml", "json", "xml", "conf", "cfg",
                "ini", "properties", "tf", "tfvars", "hcl", "dockerfile",
                "Dockerfile", "makefile", "Makefile", "md", "txt",
            ],
            skip_dirs: vec![
                ".git", "target", "node_modules", ".cargo", ".rustup",
                "dist", "build", "__pycache__", ".venv", "venv", ".tox",
            ],
            max_scan_bytes: 2 * 1024 * 1024, // 2 MiB
            check_permissions: true,
            check_duplicates: true,
        }
    }
}

// ─── Core scan ───────────────────────────────────────────────────────────────

/// Run all three scan passes on `root`.
/// Returns [`ScanReport`]; never panics on individual file errors (they are logged and skipped).
pub fn scan_dir(root: impl AsRef<Path>, opts: &ScanOptions) -> anyhow::Result<ScanReport> {
    let root = root.as_ref();
    let patterns = build_patterns();

    let mut report = ScanReport::default();
    // sha256 → (size, [path]) for duplicate detection
    let mut hash_map: HashMap<String, (u64, Vec<PathBuf>)> = HashMap::new();

    for entry in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !is_skipped(e.path(), &opts.skip_dirs))
    {
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                tracing::debug!(target: "hsm.build_scanner", "walkdir error: {err}");
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path().to_path_buf();

        // ── permission check ────────────────────────────────────────────────
        if opts.check_permissions {
            if let Some(issue) = check_permissions(&path) {
                report.perm_issues.push(issue);
            }
        }

        let meta = match std::fs::metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let size = meta.len();

        // ── duplicate detection ──────────────────────────────────────────────
        if opts.check_duplicates && size > 0 {
            if let Ok(hex) = file_sha256(&path) {
                let entry = hash_map.entry(hex).or_insert_with(|| (size, Vec::new()));
                entry.1.push(path.clone());
            }
        }

        // ── secret scan ─────────────────────────────────────────────────────
        if size == 0 || size > opts.max_scan_bytes {
            continue;
        }
        if !is_text_file(&path, &opts.text_extensions) {
            continue;
        }
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => continue, // binary or unreadable
        };

        for (lineno, line) in content.lines().enumerate() {
            for pat in &patterns {
                if let Some(m) = pat.re.find(line) {
                    let matched = m.as_str();
                    let masked = mask_secret(matched);
                    report.secret_hits.push(SecretHit {
                        path: path.clone(),
                        line: lineno + 1,
                        pattern_name: pat.name,
                        masked,
                    });
                    // Only report the first pattern match per line to avoid noise.
                    break;
                }
            }
        }
    }

    // ── build duplicate groups ───────────────────────────────────────────────
    if opts.check_duplicates {
        for (hash, (size, paths)) in hash_map {
            if paths.len() > 1 {
                report.duplicate_groups.push(DuplicateGroup {
                    content_hash: hash,
                    size,
                    paths,
                });
            }
        }
        // Stable sort by size desc, then hash for determinism.
        report
            .duplicate_groups
            .sort_by(|a, b| b.size.cmp(&a.size).then(a.content_hash.cmp(&b.content_hash)));
    }

    Ok(report)
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

fn is_skipped(path: &Path, skip_dirs: &[&str]) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|name| skip_dirs.iter().any(|s| *s == name))
        .unwrap_or(false)
}

fn is_text_file(path: &Path, extensions: &[&str]) -> bool {
    if extensions.is_empty() {
        return true;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)))
        .unwrap_or(false)
}

/// SHA-256 of file contents, hex-encoded.
fn file_sha256(path: &Path) -> anyhow::Result<String> {
    let bytes = std::fs::read(path)?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(format!("{:x}", hasher.finalize()))
}

/// Show the first 6 chars of a match, then `…[REDACTED]`.
fn mask_secret(matched: &str) -> String {
    let visible: String = matched.chars().take(6).collect();
    format!("{visible}…[REDACTED]")
}

// ─── Permission checks ────────────────────────────────────────────────────────

#[cfg(unix)]
fn check_permissions(path: &Path) -> Option<PermIssue> {
    use std::os::unix::fs::MetadataExt;

    let meta = std::fs::metadata(path).ok()?;
    let mode = meta.mode() & 0o7777;
    let name = path.file_name()?.to_str().unwrap_or("");
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");

    // World-writable files are always suspicious.
    if mode & 0o002 != 0 {
        return Some(PermIssue {
            path: path.to_path_buf(),
            mode,
            reason: "world-writable",
        });
    }

    // Private key files should be 0600 or tighter.
    let is_key_file = matches!(ext, "pem" | "key" | "p8" | "p12" | "pfx")
        || matches!(
            name,
            "id_rsa" | "id_ed25519" | "id_ecdsa" | "id_dsa" | "id_rsa.pub" | "id_ed25519.pub"
        );
    if is_key_file && mode & 0o177 != 0 {
        // Anything beyond 0600 is too open for a private key.
        return Some(PermIssue {
            path: path.to_path_buf(),
            mode,
            reason: "private key file should be mode 0600",
        });
    }

    // .env files readable by group or world.
    let is_env_file = name == ".env"
        || name.starts_with(".env.")
        || ext == "env";
    if is_env_file && mode & 0o077 != 0 {
        return Some(PermIssue {
            path: path.to_path_buf(),
            mode,
            reason: ".env file has group/world read bits set",
        });
    }

    None
}

#[cfg(not(unix))]
fn check_permissions(_path: &Path) -> Option<PermIssue> {
    // Permission-bit checks are Unix-only.
    None
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    fn make_file(dir: &Path, name: &str, content: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, content).unwrap();
        p
    }

    #[test]
    fn detects_openai_key() {
        let dir = TempDir::new().unwrap();
        make_file(
            dir.path(),
            "config.rs",
            r#"let key = "sk-aBcDeFgHiJkLmNoPqRsTuVwXyZ12345678901234";"#,
        );
        let report = scan_dir(dir.path(), &ScanOptions { check_permissions: false, check_duplicates: false, ..Default::default() }).unwrap();
        assert!(!report.secret_hits.is_empty(), "should detect OpenAI key");
        assert!(report.secret_hits.iter().any(|h| h.pattern_name == "openai_key"));
    }

    #[test]
    fn detects_duplicates() {
        let dir = TempDir::new().unwrap();
        make_file(dir.path(), "a.txt", "identical content here");
        make_file(dir.path(), "b.txt", "identical content here");
        make_file(dir.path(), "c.txt", "different content");
        let report = scan_dir(dir.path(), &ScanOptions { check_permissions: false, check_duplicates: true, ..Default::default() }).unwrap();
        assert!(!report.duplicate_groups.is_empty(), "should detect duplicates");
        let group = &report.duplicate_groups[0];
        assert_eq!(group.paths.len(), 2);
    }

    #[test]
    fn detects_aws_key() {
        let dir = TempDir::new().unwrap();
        make_file(dir.path(), "deploy.sh", "export AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE");
        let report = scan_dir(dir.path(), &ScanOptions { check_permissions: false, check_duplicates: false, ..Default::default() }).unwrap();
        assert!(report.secret_hits.iter().any(|h| h.pattern_name == "aws_access_key_id"), "should detect AWS key");
    }

    #[test]
    fn skips_target_dir() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("target");
        std::fs::create_dir_all(&target).unwrap();
        make_file(&target, "secret.rs", r#"let k = "sk-aBcDeFgHiJkLmNoPqRsTuVwXyZ1234567890";"#);
        let report = scan_dir(dir.path(), &ScanOptions::default()).unwrap();
        assert!(report.secret_hits.is_empty(), "should skip target/");
    }

    #[test]
    fn mask_shows_prefix() {
        let masked = mask_secret("sk-aBcDeFgHiJkLmNoPqRsTuVwXyZ1234");
        assert!(masked.starts_with("sk-aBc"), "prefix should be visible");
        assert!(masked.contains("[REDACTED]"));
    }
}
