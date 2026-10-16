//! hsm_creds — HSM-II credential management CLI.
//!
//! ```text
//! USAGE:
//!   hsm_creds vault init                        Init a new vault
//!   hsm_creds vault add <name> <secret>         Add a credential
//!   hsm_creds vault get <name>                  Print decrypted secret
//!   hsm_creds vault list                        List credential metadata
//!   hsm_creds vault remove <name>               Delete a credential
//!   hsm_creds vault import <file>               Import from JSON/env file
//!   hsm_creds vault import-backup <file>        Import backup (resets created_at + ID)
//!
//!   hsm_creds scan [paths...] [--fix]           Scan for plaintext secrets / bad perms
//!
//!   hsm_creds broker inject <agent> <creds...>  Print vault secrets as env vars; log the checkout
//!   hsm_creds broker list                       List logged checkouts
//!   hsm_creds broker revoke <session-id>        Close a checkout in the log (secret stays valid)
//!
//!   hsm_creds verify <name> [--adapter <spec>]  Check credential validity
//!
//!   hsm_creds skill-gen                         Generate a SKILL.md contract
//!     --slug <s> --name <n> --description <d>
//!     --holistic <p> [--do <r>]... [--dont <r>]...
//!     [--rule <cond>:<action>]...
//!     [--input <name>:<desc>] [--output <name>:<desc>]
//!     [--out <path>]
//! ```
//!
//! ## Authentication
//!
//! Passphrase is read from `$HSM_VAULT_PASS` or prompted on stdin.
//! Vault path defaults to `~/.hsm/vault/credentials.db` or `$HSM_VAULT_PATH`.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use hyper_stigmergy::creds::{
    broker::Broker,
    scanner::Scanner,
    skill_gen::{self, SkillSpec},
    vault::{ImportEntry, Vault},
    verifier,
};

const MAX_IMPORT_FILE_BYTES: u64 = 2 * 1024 * 1024;

// ---------------------------------------------------------------------------
// CLI definition
// ---------------------------------------------------------------------------

#[derive(Parser)]
#[command(
    name = "hsm_creds",
    about = "HSM-II credential management — vault, scanner, broker, verifier, skill generator",
    version
)]
struct Cli {
    /// Vault DB path (overrides $HSM_VAULT_PATH).
    #[arg(long, global = true)]
    vault_path: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Encrypted credential vault operations.
    Vault {
        #[command(subcommand)]
        action: VaultAction,
    },

    /// Scan paths for plaintext secrets, duplicates, and insecure permissions.
    Scan(ScanArgs),

    /// Credential checkout log: prints long-lived vault secrets as env vars and
    /// records the checkout. It does not mint or revoke anything upstream.
    Broker {
        #[command(subcommand)]
        action: BrokerAction,
    },

    /// Verify credential validity before recommending re-auth. Without
    /// `--adapter` this only confirms the broker-injected env var is
    /// present — it does not contact the credential's provider; pass
    /// `--adapter` for an actual validity check.
    Verify(VerifyArgs),

    /// Generate a SKILL.md contract from a spec.
    SkillGen(SkillGenArgs),
}

// ── Vault ────────────────────────────────────────────────────────────────────

#[derive(Subcommand)]
enum VaultAction {
    /// Initialise a new vault.
    Init,
    /// Add a credential (reads secret from arg or stdin if `-`).
    Add {
        name: String,
        /// Secret value, or `-` to read from stdin.
        secret: String,
        #[arg(long, short = 't', value_delimiter = ',')]
        tags: Vec<String>,
        /// Restrict this credential to a specific agent slug.
        #[arg(long)]
        agent_scope: Option<String>,
    },
    /// Print the decrypted secret for a credential.
    Get { name: String },
    /// List all credentials (metadata only — secrets are never shown).
    List,
    /// Remove a credential.
    Remove { name: String },
    /// Import credentials from a JSON array or .env file.
    Import {
        file: PathBuf,
        /// Overwrite the plaintext value in the source file with `[REDACTED]`.
        #[arg(long)]
        redact_source: bool,
    },
    /// Import a backup file — always sets created_at to now and regenerates IDs.
    ImportBackup {
        file: PathBuf,
        /// Overwrite the plaintext value in the source file with `[REDACTED]`.
        #[arg(long)]
        redact_source: bool,
    },
}

// ── Scan ─────────────────────────────────────────────────────────────────────

#[derive(Args)]
struct ScanArgs {
    /// Paths to scan (files or directories).  Defaults to current directory.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Automatically fix insecure file permissions (chmod 600).
    #[arg(long)]
    fix: bool,
    /// Output format: `table` (default) or `json`.
    #[arg(long, default_value = "table")]
    format: String,
}

// ── Broker ───────────────────────────────────────────────────────────────────

#[derive(Subcommand)]
enum BrokerAction {
    /// Print vault credentials as `export KEY=VALUE` and log the checkout.
    /// The values are the long-lived secrets, not session credentials.
    Inject {
        /// Agent slug receiving the credentials.
        agent: String,
        /// One or more credential names to inject.
        #[arg(required = true)]
        creds: Vec<String>,
        /// How long the log treats the checkout as current, in seconds (default: 3600).
        #[arg(long, default_value = "3600")]
        ttl: u64,
        /// Print as `export KEY=VALUE` (default) or `json`.
        #[arg(long, default_value = "export")]
        format: String,
    },
    /// List logged checkouts.
    List {
        /// Show all sessions including expired and revoked.
        #[arg(long)]
        all: bool,
    },
    /// Close a checkout in the log. The secret stays valid upstream; rotate it to revoke.
    Revoke { session_id: String },
}

// ── Verify ───────────────────────────────────────────────────────────────────

#[derive(Args)]
struct VerifyArgs {
    /// Credential name to verify.
    name: String,
    /// Adapter spec: `http:<url>`, `supabase:<url>`, `anthropic`, `openai`, `env:<VAR>`.
    #[arg(long, short = 'a')]
    adapter: Option<String>,
}

// ── Skill Gen ────────────────────────────────────────────────────────────────

#[derive(Args)]
struct SkillGenArgs {
    /// Machine-readable slug.
    #[arg(long, required = true)]
    slug: String,
    /// Display name (heading).
    #[arg(long, required = true)]
    name: String,
    /// One-line description (YAML frontmatter).
    #[arg(long, required = true)]
    description: String,
    /// Holistic paragraph.
    #[arg(long, required = true)]
    holistic: String,
    /// DO rules (repeatable).
    #[arg(long = "do")]
    dos: Vec<String>,
    /// DON'T rules (repeatable).
    #[arg(long = "dont")]
    donts: Vec<String>,
    /// IF/THEN rules as `condition:action` (repeatable).
    #[arg(long = "rule")]
    rules: Vec<String>,
    /// Input params as `name:description` (repeatable).
    #[arg(long)]
    input: Vec<String>,
    /// Output params as `name:description` (repeatable).
    #[arg(long)]
    output: Vec<String>,
    /// Output file path.  Omit to print to stdout.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Parent agent slug (optional).
    #[arg(long)]
    agent_slug: Option<String>,
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let vault_path = cli
        .vault_path
        .or_else(|| std::env::var_os("HSM_VAULT_PATH").map(PathBuf::from))
        .unwrap_or_else(Vault::default_path);

    match cli.cmd {
        Command::Vault { action } => run_vault(action, &vault_path).await,
        Command::Scan(args) => run_scan(args),
        Command::Broker { action } => run_broker(action, &vault_path),
        Command::Verify(args) => run_verify(args, &vault_path).await,
        Command::SkillGen(args) => run_skill_gen(args),
    }
}

// ---------------------------------------------------------------------------
// Vault handlers
// ---------------------------------------------------------------------------

async fn run_vault(action: VaultAction, vault_path: &std::path::Path) -> Result<()> {
    match action {
        VaultAction::Init => {
            let pass = read_passphrase("New vault passphrase: ")?;
            let confirm = read_passphrase("Confirm passphrase: ")?;
            if pass.is_empty() {
                bail!("passphrase must not be empty");
            }
            if pass != confirm {
                bail!("passphrases do not match");
            }
            let vault = Vault::init(vault_path, &pass)
                .with_context(|| format!("init vault at {}", vault_path.display()))?;
            let _ = vault;
            println!("✓ Vault initialised at {}", vault_path.display());
            println!("  Set $HSM_VAULT_PASS or use --vault-path to open it.");
        }

        VaultAction::Add {
            name,
            secret,
            tags,
            agent_scope,
        } => {
            let vault = open_vault(vault_path)?;
            let secret_val = if secret == "-" {
                read_stdin_line("Secret value: ")?
            } else {
                secret
            };
            let tag_refs: Vec<&str> = tags.iter().map(|s| s.as_str()).collect();
            let id = vault.add(&name, &secret_val, &tag_refs, agent_scope.as_deref(), None)?;
            println!("✓ Added '{name}' (id: {id})");
        }

        VaultAction::Get { name } => {
            let vault = open_vault(vault_path)?;
            let secret = vault.get(&name)?;
            // Print directly — caller pipes or redirects as needed.
            println!("{secret}");
        }

        VaultAction::List => {
            let vault = open_vault(vault_path)?;
            let entries = vault.list()?;
            if entries.is_empty() {
                println!("Vault is empty.");
                return Ok(());
            }
            print_banner("CREDENTIALS");
            println!("{:<36}  {:<32}  {:<24}  SCOPE", "ID", "NAME", "CREATED");
            println!("{}", "-".repeat(110));
            for e in &entries {
                let scope = e.agent_scope.as_deref().unwrap_or("—");
                let created = e.created_at.format("%Y-%m-%d %H:%M UTC");
                println!("{:<36}  {:<32}  {:<24}  {}", e.id, e.name, created, scope);
            }
            println!("\n{} credential(s)", entries.len());
        }

        VaultAction::Remove { name } => {
            let vault = open_vault(vault_path)?;
            vault.remove(&name)?;
            println!("✓ Removed '{name}'");
        }

        VaultAction::Import {
            file,
            redact_source,
        } => {
            let vault = open_vault(vault_path)?;
            let entries = parse_import_file(&file)?;
            let n = entries.len();
            let stats = vault.import(entries, false, redact_source)?;
            if redact_source {
                redact_file(&file)?;
            }
            println!(
                "✓ Imported {n} entries: {} inserted, {} updated, {} skipped{}",
                stats.inserted,
                stats.updated,
                stats.skipped,
                if redact_source {
                    " (source redacted)"
                } else {
                    ""
                }
            );
        }

        VaultAction::ImportBackup {
            file,
            redact_source,
        } => {
            let vault = open_vault(vault_path)?;
            let entries = parse_import_file(&file)?;
            let n = entries.len();
            // is_backup=true → created_at set to now, IDs regenerated.
            let stats = vault.import(entries, true, redact_source)?;
            if redact_source {
                redact_file(&file)?;
            }
            println!(
                "✓ Imported backup — {n} entries: {} inserted, {} updated{}",
                stats.inserted,
                stats.updated,
                if redact_source {
                    " (source redacted)"
                } else {
                    ""
                }
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scan handler
// ---------------------------------------------------------------------------

fn run_scan(args: ScanArgs) -> Result<()> {
    let scanner = Scanner::new();
    let path_refs: Vec<&std::path::Path> = args.paths.iter().map(|p| p.as_path()).collect();
    let findings = scanner.scan(&path_refs)?;

    if findings.is_empty() {
        println!("✓ No findings.");
        return Ok(());
    }

    if args.format == "json" {
        println!("{}", serde_json::to_string_pretty(&findings)?);
    } else {
        print_banner(&format!("SCAN RESULTS — {} finding(s)", findings.len()));
        for f in &findings {
            let sev = format!("{:?}", f.severity).to_uppercase();
            println!(
                "[{sev:<8}] {:?}  {}:{}  ({})  {}",
                f.finding_type,
                f.path.display(),
                f.line,
                f.pattern_name,
                f.snippet,
            );
        }
    }

    if args.fix {
        let fixed = scanner.fix_permissions(&findings)?;
        if fixed > 0 {
            println!("\n✓ Fixed permissions on {fixed} file(s) (chmod 600).");
        }
    }

    // Non-zero exit if any Critical/High findings.
    let has_critical = findings.iter().any(|f| {
        matches!(
            f.severity,
            hyper_stigmergy::creds::scanner::Severity::Critical
                | hyper_stigmergy::creds::scanner::Severity::High
        )
    });
    if has_critical {
        std::process::exit(1);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Broker handlers
// ---------------------------------------------------------------------------

fn run_broker(action: BrokerAction, vault_path: &std::path::Path) -> Result<()> {
    match action {
        BrokerAction::Inject {
            agent,
            creds,
            ttl,
            format,
        } => {
            let vault = open_vault(vault_path)?;
            let broker = Broker::new(&vault);
            let cred_refs: Vec<&str> = creds.iter().map(|s| s.as_str()).collect();
            let (session, env_vars) = broker.inject(&agent, &cred_refs, ttl)?;

            if format == "json" {
                let out = serde_json::json!({
                    "session_id": session.id,
                    "agent_id": session.agent_id,
                    "expires_at": session.expires_at.to_rfc3339(),
                    "ttl_remaining_secs": session.ttl_remaining_secs(),
                    "env_vars": env_vars.keys().collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                // Shell-eval-friendly output.
                println!(
                    "# Checkout: {} (logged as current for {}s; these are long-lived secrets)",
                    session.id,
                    session.ttl_remaining_secs()
                );
                for (k, v) in &env_vars {
                    // Shell-escape the value.
                    println!("export {}={}", k, shell_quote(v));
                }
            }
        }

        BrokerAction::List { all } => {
            let vault = open_vault(vault_path)?;
            let broker = Broker::new(&vault);
            let sessions = if all {
                broker.list_all()?
            } else {
                broker.list_active()?
            };
            if sessions.is_empty() {
                println!("No {} sessions.", if all { "" } else { "active " });
                return Ok(());
            }
            print_banner(if all {
                "ALL SESSIONS"
            } else {
                "ACTIVE SESSIONS"
            });
            println!(
                "{:<36}  {:<20}  {:<24}  TTL(s)  REVOKED",
                "ID", "AGENT", "EXPIRES"
            );
            println!("{}", "-".repeat(100));
            for s in &sessions {
                println!(
                    "{:<36}  {:<20}  {:<24}  {:<7}  {}",
                    s.id,
                    s.agent_id,
                    s.expires_at.format("%Y-%m-%d %H:%M UTC"),
                    s.ttl_remaining_secs(),
                    if s.revoked { "yes" } else { "no" },
                );
            }
        }

        BrokerAction::Revoke { session_id } => {
            let vault = open_vault(vault_path)?;
            let broker = Broker::new(&vault);
            broker.revoke(&session_id)?;
            println!(
                "✓ Checkout '{session_id}' closed in the log. The secret is still valid; rotate it to revoke."
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Verify handler
// ---------------------------------------------------------------------------

async fn run_verify(args: VerifyArgs, vault_path: &std::path::Path) -> Result<()> {
    let vault = open_vault(vault_path)?;
    let secret = vault.get(&args.name)?;

    let adapter_spec = args.adapter.as_deref().unwrap_or("env:");
    let adapter = if adapter_spec == "env:" {
        // Default: just confirm the env var name the broker would inject.
        let var = crate_env_var_name(&args.name);
        hyper_stigmergy::creds::verifier::Adapter::EnvPresent { var_name: var }
    } else {
        verifier::parse_adapter(adapter_spec)?
    };

    let result = verifier::verify(&args.name, &secret, &adapter).await?;

    let icon = if result.valid { "✓" } else { "✗" };
    println!(
        "{icon} {} — adapter: {} — status: {} — {}",
        result.cred_name,
        result.adapter,
        result
            .status_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "—".to_string()),
        result.message,
    );
    if result.recommend_reauth {
        println!("  ⚠ Re-authentication recommended.");
        std::process::exit(1);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Skill gen handler
// ---------------------------------------------------------------------------

fn run_skill_gen(args: SkillGenArgs) -> Result<()> {
    let mut spec = SkillSpec::new(&args.slug, &args.name, &args.description, &args.holistic);
    spec.agent_slug = args.agent_slug;
    for rule in &args.dos {
        spec.dos.push(rule.clone());
    }
    for rule in &args.donts {
        spec.donts.push(rule.clone());
    }
    for rule_str in &args.rules {
        let (cond, action) = rule_str.split_once(':').ok_or_else(|| {
            anyhow::anyhow!("--rule must be `condition:action`, got '{rule_str}'")
        })?;
        spec.rules.push(skill_gen::SkillRule {
            condition: cond.trim().to_string(),
            action: action.trim().to_string(),
        });
    }
    for i in &args.input {
        let (name, desc) = i
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("--input must be `name:description`, got '{i}'"))?;
        spec.inputs.push(skill_gen::SkillParam {
            name: name.trim().to_string(),
            description: desc.trim().to_string(),
            required: true,
        });
    }
    for o in &args.output {
        let (name, desc) = o
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("--output must be `name:description`, got '{o}'"))?;
        spec.outputs.push(skill_gen::SkillParam {
            name: name.trim().to_string(),
            description: desc.trim().to_string(),
            required: true,
        });
    }

    let md = skill_gen::generate(&spec);

    match &args.out {
        Some(path) => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, &md)?;
            println!("✓ Written to {}", path.display());
        }
        None => print!("{md}"),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn open_vault(path: &std::path::Path) -> Result<Vault> {
    let pass = match std::env::var("HSM_VAULT_PASS") {
        Ok(p) => p,
        Err(_) => {
            read_passphrase("Vault passphrase: ").context("read vault passphrase from stdin")?
        }
    };
    Vault::open(path, &pass).with_context(|| format!("open vault at {}", path.display()))
}

/// RAII guard that disables local echo on stdin's controlling terminal while
/// held, so a passphrase typed at the prompt is not shown on screen or left
/// in the scrollback. Fully inert — no syscalls beyond the `isatty` probe —
/// when stdin is not a TTY (piped input, `vault init </dev/null`, CI).
#[cfg(unix)]
struct EchoGuard {
    original: libc::termios,
    active: bool,
}

#[cfg(unix)]
impl EchoGuard {
    fn disable() -> Self {
        let fd = libc::STDIN_FILENO;
        let mut term: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: `term` is only read once tcgetattr has populated it, and
        // the untouched copy captured here is what Drop restores.
        let active = unsafe {
            if libc::isatty(fd) == 0 || libc::tcgetattr(fd, &mut term) != 0 {
                false
            } else {
                let mut no_echo = term;
                no_echo.c_lflag &= !libc::ECHO;
                libc::tcsetattr(fd, libc::TCSANOW, &no_echo) == 0
            }
        };
        Self {
            original: term,
            active,
        }
    }
}

#[cfg(unix)]
impl Drop for EchoGuard {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: restores the exact settings this guard read via
            // tcgetattr in `disable`.
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.original);
            }
        }
    }
}

#[cfg(not(unix))]
struct EchoGuard {
    active: bool,
}

#[cfg(not(unix))]
impl EchoGuard {
    fn disable() -> Self {
        Self { active: false }
    }
}

fn read_passphrase(prompt: &str) -> Result<String> {
    eprint!("{prompt}");
    io::stderr().flush().ok();
    // Disable local echo on a real terminal so the passphrase is not shown;
    // falls back to plain (echoed) stdin when input is piped, redirected, or
    // not a TTY at all.
    let guard = EchoGuard::disable();
    let echoed_off = guard.active;
    let stdin = io::stdin();
    let mut line = String::new();
    let read_result = stdin.lock().read_line(&mut line);
    drop(guard);
    if echoed_off {
        eprintln!();
    }
    read_result?;
    Ok(line.trim_end_matches(['\n', '\r']).to_string())
}

fn read_stdin_line(prompt: &str) -> Result<String> {
    read_passphrase(prompt)
}

/// Parse an import file.  Supports two formats:
///
/// **JSON array** (`[{"name":"KEY","secret":"val",...}]`):
/// ```json
/// [{"name":"OPENAI_KEY","secret":"sk-...","tags":["llm"],"agent_scope":"ceo"}]
/// ```
///
/// **.env / shell** (`KEY=value` lines, `#` comments ignored):
/// ```env
/// OPENAI_API_KEY=sk-...
/// SUPABASE_URL=https://...
/// ```
fn parse_import_file(path: &std::path::Path) -> Result<Vec<ImportEntry>> {
    let content = read_text_file_limited(path, MAX_IMPORT_FILE_BYTES)
        .with_context(|| format!("read {}", path.display()))?;

    // JSON array detection.
    let trimmed = content.trim_start();
    if trimmed.starts_with('[') {
        #[derive(serde::Deserialize)]
        struct JsonEntry {
            name: String,
            secret: String,
            #[serde(default)]
            tags: Vec<String>,
            agent_scope: Option<String>,
        }
        let entries: Vec<JsonEntry> =
            serde_json::from_str(trimmed).context("parse JSON import file")?;
        return Ok(entries
            .into_iter()
            .map(|e| ImportEntry {
                name: e.name,
                secret: e.secret,
                tags: e.tags,
                agent_scope: e.agent_scope,
                expires_at: None,
            })
            .collect());
    }

    // .env format.
    let mut entries = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Shell scripts often source their env files, so a line may be
        // prefixed with `export `; strip it so the name doesn't include it.
        let line = line.strip_prefix("export ").unwrap_or(line);
        if let Some((key, val)) = line.split_once('=') {
            let val = strip_inline_comment(val.trim());
            entries.push(ImportEntry {
                name: key.trim().to_string(),
                secret: val.trim().trim_matches('"').trim_matches('\'').to_string(),
                tags: vec!["env-import".to_string()],
                agent_scope: None,
                expires_at: None,
            });
        }
    }
    Ok(entries)
}

/// Strip a trailing shell-style ` # comment` from a `.env` value, unless the
/// value is quoted (in which case a `#` inside the quotes is kept verbatim).
fn strip_inline_comment(val: &str) -> &str {
    let bytes = val.as_bytes();
    if matches!(bytes.first(), Some(b'"') | Some(b'\'')) {
        let quote = bytes[0] as char;
        return match val[1..].find(quote) {
            Some(rel) => &val[..rel + 2],
            None => val,
        };
    }
    let mut prev_was_space = true;
    for (i, c) in val.char_indices() {
        if c == '#' && prev_was_space {
            return val[..i].trim_end();
        }
        prev_was_space = c.is_whitespace();
    }
    val
}

/// Overwrite the plaintext secret in `file` with `[REDACTED]`. Mirrors the
/// two formats `parse_import_file` accepts: a JSON array (each entry's
/// `secret` field is rewritten, every other field left untouched) or a
/// `.env`-style file (`KEY=VALUE` lines have their value replaced).
fn redact_file(path: &std::path::Path) -> Result<()> {
    let content = read_text_file_limited(path, MAX_IMPORT_FILE_BYTES)
        .with_context(|| format!("read {}", path.display()))?;
    if content.trim_start().starts_with('[') {
        return redact_json_import_file(path, &content);
    }
    let redacted: Vec<String> = content
        .lines()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with('#') || trimmed.is_empty() {
                return line.to_string();
            }
            if let Some((key, _)) = trimmed.split_once('=') {
                return format!("{key}=[REDACTED]");
            }
            line.to_string()
        })
        .collect();
    std::fs::write(path, redacted.join("\n") + "\n")?;
    Ok(())
}

/// Rewrite the `secret` field of every entry in a JSON-array import file to
/// `[REDACTED]`, preserving every other field (name, tags, agent_scope, and
/// any field this CLI does not itself read) exactly as written.
fn redact_json_import_file(path: &std::path::Path, content: &str) -> Result<()> {
    let mut entries: Vec<serde_json::Value> = serde_json::from_str(content.trim_start())
        .context("parse JSON import file for redaction")?;
    for entry in &mut entries {
        if let Some(object) = entry.as_object_mut() {
            if object.contains_key("secret") {
                object.insert(
                    "secret".to_string(),
                    serde_json::Value::String("[REDACTED]".to_string()),
                );
            }
        }
    }
    let redacted =
        serde_json::to_string_pretty(&entries).context("serialize redacted JSON import file")?;
    std::fs::write(path, redacted + "\n")?;
    Ok(())
}

fn read_text_file_limited(path: &std::path::Path, max_bytes: u64) -> Result<String> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        bail!("{} is not a regular file", path.display());
    }
    if meta.len() > max_bytes {
        bail!("{} exceeds {max_bytes} bytes", path.display());
    }
    std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))
}

fn shell_quote(s: &str) -> String {
    // Single-quote the value; escape any single quotes inside.
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn print_banner(title: &str) {
    // Char count, not byte length — a multi-byte title (e.g. an em dash)
    // must not make the border wider than the rendered text.
    let line = "─".repeat(title.chars().count() + 4);
    println!("┌{line}┐");
    println!("│  {title}  │");
    println!("└{line}┘");
}

fn crate_env_var_name(name: &str) -> String {
    // Mirrors broker::to_env_var_name exactly (including its Unicode
    // `to_uppercase`, not `to_ascii_uppercase`) so the env var this checks
    // is always the one the broker actually injects for non-ASCII names too.
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_uppercase().next().unwrap()
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod redact_file_tests {
    use super::redact_file;

    fn write_temp(name: &str, content: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "hsm_creds_redact_test_{name}_{}_{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn redacts_json_import_secrets_without_dropping_other_fields() {
        let path = write_temp(
            "json",
            r#"[
  {"name":"stripe","secret":"sk-live-abcdef1234567890","tags":["billing"],"agent_scope":"finance"},
  {"name":"padded","secret":"YmFzZTY0cGFkZGluZz09"}
]"#,
        );
        redact_file(&path).unwrap();
        let rewritten = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).ok();

        assert!(
            !rewritten.contains("sk-live-abcdef1234567890"),
            "plaintext secret must not survive redaction: {rewritten}"
        );
        assert!(
            !rewritten.contains("YmFzZTY0cGFkZGluZz09"),
            "base64-padded secret must not survive redaction: {rewritten}"
        );
        let entries: Vec<serde_json::Value> = serde_json::from_str(&rewritten).unwrap();
        assert_eq!(entries[0]["secret"], "[REDACTED]");
        assert_eq!(entries[0]["name"], "stripe");
        assert_eq!(entries[0]["tags"], serde_json::json!(["billing"]));
        assert_eq!(entries[0]["agent_scope"], "finance");
        assert_eq!(entries[1]["secret"], "[REDACTED]");
        assert_eq!(entries[1]["name"], "padded");
    }

    #[test]
    fn redacts_env_import_secrets() {
        let path = write_temp("env", "# comment\nHSM_VAULT_PASS=hunter2\n\nEMPTY_OK=\n");
        redact_file(&path).unwrap();
        let rewritten = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).ok();

        assert!(!rewritten.contains("hunter2"));
        assert!(rewritten.contains("HSM_VAULT_PASS=[REDACTED]"));
        assert!(rewritten.contains("# comment"));
    }
}
