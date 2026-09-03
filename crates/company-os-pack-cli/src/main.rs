use anyhow::{bail, Context, Result};
use chrono::Utc;
use clap::{Args, Parser, Subcommand};
use company_os_core::pack::{
    compile_context_bundle, AuthenticatedCompanyContext, InstalledPack, PackResolutionRequest,
    DEFAULT_CONTEXT_MAX_BYTES, DEFAULT_CONTEXT_MAX_TOKENS, DEFAULT_CONTEXT_TTL_SECONDS,
};
use hsm_api_contract::PackManifest;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Debug, Parser)]
#[command(
    name = "company-os",
    about = "Company OS control-plane and pack tooling"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Work with portable Company OS operating packs.
    Pack {
        #[command(subcommand)]
        command: PackCommand,
    },
}

#[derive(Debug, Subcommand)]
enum PackCommand {
    /// Validate a manifest and its local content declarations.
    Validate(PackPathArgs),
    /// Resolve a pack against a preview company context and print the bundle.
    Preview(PreviewArgs),
    /// Validate declared pack tests and local content references.
    Test(PackPathArgs),
    /// Produce a deterministic JSON export with secret-looking files omitted.
    Export(ExportArgs),
    /// Install requires the authenticated Company OS registry; no local
    /// mutation is performed by this offline CLI yet.
    Install(PackPathArgs),
    /// Deployment requires the authenticated Company OS control plane.
    Deploy(PackPathArgs),
}

#[derive(Debug, Args)]
struct PackPathArgs {
    /// Pack directory or manifest path.
    path: PathBuf,
}

#[derive(Debug, Args)]
struct PreviewArgs {
    /// Pack directory or manifest path.
    path: PathBuf,
    #[arg(long)]
    company_id: Option<String>,
    #[arg(long)]
    principal_id: Option<String>,
    #[arg(long)]
    industry: Option<String>,
    #[arg(long)]
    locale: Option<String>,
    #[arg(long)]
    role: Option<String>,
    #[arg(long)]
    task: Option<String>,
    /// Host-provided connector binding. Repeat for each available connector.
    #[arg(long = "connector")]
    connectors: Vec<String>,
    /// Host-provided exact data scope. Repeat for each granted scope.
    #[arg(long = "scope")]
    scopes: Vec<String>,
    #[arg(long, default_value_t = DEFAULT_CONTEXT_TTL_SECONDS)]
    ttl_seconds: u64,
    #[arg(long, default_value_t = DEFAULT_CONTEXT_MAX_BYTES)]
    max_context_bytes: u64,
    #[arg(long, default_value_t = DEFAULT_CONTEXT_MAX_TOKENS)]
    max_context_tokens: u64,
}

#[derive(Debug, Args)]
struct ExportArgs {
    /// Pack directory or manifest path.
    path: PathBuf,
    /// Required acknowledgement that secret-looking files are omitted.
    #[arg(long)]
    redact: bool,
    /// Write the export envelope to this path; stdout is used when omitted.
    #[arg(long)]
    out: Option<PathBuf>,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Pack { command } => match command {
            PackCommand::Validate(args) => validate_command(&args.path),
            PackCommand::Preview(args) => preview_command(args),
            PackCommand::Test(args) => test_command(&args.path),
            PackCommand::Export(args) => export_command(args),
            PackCommand::Install(args) => unsupported_command("install", &args.path),
            PackCommand::Deploy(args) => unsupported_command("deploy", &args.path),
        },
    }
}

fn validate_command(path: &Path) -> Result<()> {
    let loaded = load_pack(path)?;
    let content = validate_local_content(&loaded.root, &loaded.manifest)?;
    let digest = loaded.manifest.canonical_digest()?;
    print_json(&json!({
        "ok": true,
        "command": "pack validate",
        "manifestPath": loaded.manifest_path,
        "manifest": loaded.manifest,
        "digest": digest,
        "declaredContent": content,
    }))
}

fn preview_command(args: PreviewArgs) -> Result<()> {
    let loaded = load_pack(&args.path)?;
    loaded.manifest.validate().map_err(anyhow::Error::msg)?;
    let task = args
        .task
        .or_else(|| loaded.manifest.supported_tasks.first().cloned())
        .context("pack has no supported task; pass --task")?;
    let company_id = args
        .company_id
        .or_else(|| loaded.manifest.company_ids.first().cloned())
        .unwrap_or_else(|| "preview-company".into());
    let industry = args
        .industry
        .or_else(|| loaded.manifest.industries.first().cloned());
    let locale = args
        .locale
        .or_else(|| loaded.manifest.locales.first().cloned())
        .unwrap_or_else(|| "en-CA".into());
    let role = args.role.or_else(|| loaded.manifest.roles.first().cloned());
    let connectors = if args.connectors.is_empty() {
        loaded
            .manifest
            .connectors
            .iter()
            .chain(loaded.manifest.requires.iter())
            .cloned()
            .collect()
    } else {
        args.connectors.into_iter().collect()
    };
    let request = PackResolutionRequest {
        company: AuthenticatedCompanyContext {
            company_id,
            principal_id: args
                .principal_id
                .unwrap_or_else(|| "preview-principal".into()),
            company_aliases: BTreeSet::new(),
            industry,
            locale,
            role,
            active_pack_ids: BTreeSet::from([loaded.manifest.id.clone()]),
            available_connectors: connectors,
            permitted_data_scopes: args.scopes.into_iter().collect(),
            policies: Vec::new(),
        },
        company_os_version: "1.0.0".into(),
        task,
        installed_packs: vec![InstalledPack {
            manifest: loaded.manifest,
            active: true,
            priority: 0,
        }],
        now: Utc::now(),
        ttl_seconds: args.ttl_seconds,
        max_context_bytes: args.max_context_bytes,
        max_context_tokens: args.max_context_tokens,
        sensitivity: hsm_api_contract::PackSensitivity::Internal,
        sources: Vec::new(),
    };
    let bundle = compile_context_bundle(&request).map_err(anyhow::Error::msg)?;
    print_json(&json!({
        "ok": true,
        "command": "pack preview",
        "mode": "diagnostic_only",
        "bundle": bundle,
        "governance": {
            "pack_is_descriptive": true,
            "permissions_are_host_derived": true,
            "execution": "not_performed",
        }
    }))
}

fn test_command(path: &Path) -> Result<()> {
    let loaded = load_pack(path)?;
    let declared_content = validate_local_content(&loaded.root, &loaded.manifest)?;
    let mut tests = Vec::new();
    for relative in &loaded.manifest.tests {
        let test_path = safe_join(&loaded.root, relative)?;
        if !test_path.is_file() {
            bail!("declared pack test does not exist: {relative}");
        }
        let metadata = fs::metadata(&test_path)
            .with_context(|| format!("read test metadata {}", test_path.display()))?;
        if metadata.len() > 1_000_000 {
            bail!("declared pack test is larger than 1 MiB: {relative}");
        }
        let mut bytes = Vec::new();
        fs::File::open(&test_path)
            .with_context(|| format!("open test {relative}"))?
            .read_to_end(&mut bytes)
            .with_context(|| format!("read test {relative}"))?;
        let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
        tests.push(json!({
            "path": relative,
            "bytes": bytes.len(),
            "digest": digest,
            "readable": std::str::from_utf8(&bytes).is_ok(),
        }));
    }
    print_json(&json!({
        "ok": true,
        "command": "pack test",
        "manifestPath": loaded.manifest_path,
        "manifestDigest": loaded.manifest.canonical_digest()?,
        "tests": tests,
        "declaredContent": declared_content,
        "execution": "offline_contract_checks_only",
    }))
}

fn export_command(args: ExportArgs) -> Result<()> {
    if !args.redact {
        bail!("refusing unredacted pack export; pass --redact");
    }
    let loaded = load_pack(&args.path)?;
    let declared_content = validate_local_content(&loaded.root, &loaded.manifest)?;
    let manifest_digest = loaded.manifest.canonical_digest()?;
    let mut files = Vec::new();
    let mut omissions = Vec::new();
    let root = fs::canonicalize(&loaded.root)
        .with_context(|| format!("canonicalize pack root {}", loaded.root.display()))?;

    for entry in WalkDir::new(&root).follow_links(false) {
        let entry = entry.with_context(|| format!("walk pack root {}", root.display()))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let relative = entry
            .path()
            .strip_prefix(&root)
            .with_context(|| format!("relative export path {}", entry.path().display()))?;
        let relative = relative.to_string_lossy().replace('\\', "/");
        if is_secret_looking_path(&relative) {
            omissions.push(json!({
                "path": relative,
                "reason": "secret_looking_path",
            }));
            continue;
        }
        let bytes = fs::read(entry.path())
            .with_context(|| format!("read export file {}", entry.path().display()))?;
        let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
        match String::from_utf8(bytes.clone()) {
            Ok(text) if !contains_secret_marker(&text) => files.push(json!({
                "path": relative,
                "bytes": bytes.len(),
                "digest": digest,
                "text": text,
            })),
            Ok(_) => omissions.push(json!({
                "path": relative,
                "bytes": bytes.len(),
                "digest": digest,
                "reason": "secret_marker",
            })),
            Err(_) => omissions.push(json!({
                "path": relative,
                "bytes": bytes.len(),
                "digest": digest,
                "reason": "binary_file",
            })),
        }
    }
    files.sort_by(|left, right| left["path"].as_str().cmp(&right["path"].as_str()));
    omissions.sort_by(|left, right| left["path"].as_str().cmp(&right["path"].as_str()));
    let envelope = json!({
        "schema": "hsm.company_os.pack_export.v1",
        "redacted": true,
        "manifest": loaded.manifest,
        "manifestDigest": manifest_digest,
        "files": files,
        "omissions": omissions,
        "declaredContent": declared_content,
    });
    let output = serde_json::to_string_pretty(&envelope)?;
    if let Some(out) = args.out {
        if let Some(parent) = out.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .with_context(|| format!("create export parent {}", parent.display()))?;
        }
        fs::write(&out, format!("{output}\n"))
            .with_context(|| format!("write redacted export {}", out.display()))?;
        eprintln!("wrote redacted Company OS pack export to {}", out.display());
        return Ok(());
    }
    println!("{output}");
    Ok(())
}

fn unsupported_command(command: &str, path: &Path) -> Result<()> {
    bail!(
        "pack {command} is not available in the offline CLI for {}; authenticated Company OS registry/control-plane routes are required; no mutation was performed",
        path.display()
    )
}

struct LoadedPack {
    root: PathBuf,
    manifest_path: PathBuf,
    manifest: PackManifest,
}

fn load_pack(path: &Path) -> Result<LoadedPack> {
    let manifest_path = resolve_manifest_path(path)?;
    let bytes = fs::read(&manifest_path)
        .with_context(|| format!("read pack manifest {}", manifest_path.display()))?;
    let manifest = parse_manifest(&manifest_path, &bytes)?;
    manifest.validate().map_err(anyhow::Error::msg)?;
    let root = manifest_path
        .parent()
        .map(Path::to_path_buf)
        .context("pack manifest has no parent directory")?;
    Ok(LoadedPack {
        root,
        manifest_path,
        manifest,
    })
}

fn resolve_manifest_path(path: &Path) -> Result<PathBuf> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    if !path.is_dir() {
        bail!("pack path does not exist: {}", path.display());
    }
    for name in ["manifest.json", "manifest.yaml", "manifest.yml"] {
        let candidate = path.join(name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    bail!(
        "pack directory has no manifest.json, manifest.yaml, or manifest.yml: {}",
        path.display()
    )
}

fn parse_manifest(path: &Path, bytes: &[u8]) -> Result<PackManifest> {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("yaml" | "yml") => serde_yaml::from_slice(bytes)
            .with_context(|| format!("parse YAML pack manifest {}", path.display())),
        _ => serde_json::from_slice(bytes)
            .with_context(|| format!("parse JSON pack manifest {}", path.display())),
    }
}

fn validate_local_content(root: &Path, manifest: &PackManifest) -> Result<Vec<Value>> {
    let mut declared = Vec::new();
    for relative in manifest.content.paths() {
        let path = safe_join(root, &relative)?;
        if !path.is_file() {
            bail!("declared pack content does not exist: {relative}");
        }
        let bytes = fs::metadata(&path)
            .with_context(|| format!("read content metadata {relative}"))?
            .len();
        declared.push(json!({
            "path": relative,
            "bytes": bytes,
        }));
    }
    declared.sort_by(|left, right| left["path"].as_str().cmp(&right["path"].as_str()));
    Ok(declared)
}

fn safe_join(root: &Path, relative: &str) -> Result<PathBuf> {
    let relative_path = Path::new(relative);
    if relative_path.is_absolute()
        || relative_path.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir | std::path::Component::RootDir
            )
        })
    {
        bail!("pack path is not a safe relative path: {relative}");
    }
    let root = fs::canonicalize(root)
        .with_context(|| format!("canonicalize pack root {}", root.display()))?;
    let candidate = root.join(relative_path);
    if let Ok(canonical) = fs::canonicalize(&candidate) {
        if !canonical.starts_with(&root) {
            bail!("pack path escapes the pack root: {relative}");
        }
    }
    Ok(candidate)
}

fn is_secret_looking_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.starts_with('.')
        || lower.contains(".env")
        || lower.contains("secret")
        || lower.contains("credential")
        || lower.contains("private_key")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
}

fn contains_secret_marker(text: &str) -> bool {
    text.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        [
            "api_key=",
            "api-key:",
            "access_token=",
            "access-token:",
            "client_secret=",
            "client-secret:",
            "password=",
            "password:",
            "private_key=",
            "private-key:",
            "bearer ",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
    })
}

fn print_json(value: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}
