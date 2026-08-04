//! Explicit review workflow for instruction-hygiene proposals.
//!
//! The scheduled agent only creates proposals. A separate verifier signs one,
//! and a later explicit apply command verifies hashes, protected rules, the
//! detached signature, and a mandatory backup before replacing any file.

use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use clap::{Parser, Subcommand};
use ed25519_dalek::SigningKey;
use hyper_stigmergy::personal::{
    md_hygiene::{apply_approved_proposal, load_proposal, sign_proposal, TrustedHygieneVerifiers},
    resolve_hsmii_home,
};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(name = "hsm_hygiene")]
#[command(about = "Review and explicitly approve instruction-hygiene proposals")]
struct Cli {
    /// Agent home. Defaults to HSMII_HOME or ~/.hsmii.
    #[arg(long, global = true)]
    home: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List proposal manifests without changing instructions.
    List,
    /// Generate a verifier keypair and one-entry trusted-verifier policy.
    Keygen {
        #[arg(long)]
        verifier: String,
        /// New file for the base64 private signing key; creation fails if it exists.
        #[arg(long)]
        signing_key_output: PathBuf,
        /// New JSON policy file containing the corresponding public key.
        #[arg(long)]
        trusted_verifier_output: PathBuf,
    },
    /// Create a detached approval signed by a separate verifier.
    Sign {
        #[arg(long)]
        proposal: PathBuf,
        #[arg(long)]
        verifier: String,
        /// File containing a base64-encoded 32-byte Ed25519 private key.
        #[arg(long)]
        signing_key_file: PathBuf,
        /// Defaults to approval.json next to the proposal manifest.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Apply a signed proposal after all fail-closed checks and backup.
    Apply {
        #[arg(long)]
        proposal: PathBuf,
        #[arg(long)]
        approval: PathBuf,
        /// JSON file containing {"verifiers":[{"verifier":"...","public_key_base64":"..."}]}.
        #[arg(long)]
        trusted_verifiers_file: PathBuf,
        /// Existing operator-controlled directory outside HSMII_HOME.
        #[arg(long)]
        backup_root: PathBuf,
    },
}

fn write_new_file(path: &Path, contents: &[u8], private: bool) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if private { 0o600 } else { 0o644 });
    }
    let mut file = options
        .open(path)
        .with_context(|| format!("create protected hygiene file {}", path.display()))?;
    use std::io::Write;
    file.write_all(contents)?;
    file.sync_all()?;
    Ok(())
}

fn require_outside_agent_home(home: &Path, path: &Path, label: &str) -> Result<()> {
    let canonical_home = home
        .canonicalize()
        .with_context(|| format!("resolve agent home {}", home.display()))?;
    let anchor = if path.exists() {
        path.canonicalize()?
    } else {
        path.parent()
            .unwrap_or_else(|| Path::new("."))
            .canonicalize()?
            .join(path.file_name().unwrap_or_default())
    };
    anyhow::ensure!(
        !anchor.starts_with(&canonical_home),
        "{label} must be outside the agent-writable home {}",
        canonical_home.display()
    );
    Ok(())
}

fn list_proposals(home: &Path) -> Result<()> {
    let root = home.join("memory/hygiene-proposals");
    let mut manifests = Vec::new();
    if root.is_dir() {
        for entry in std::fs::read_dir(&root)? {
            let path = entry?.path().join("proposal.json");
            if path.is_file() {
                manifests.push(path);
            }
        }
    }
    manifests.sort();
    let proposals = manifests
        .iter()
        .map(|path| {
            let proposal = load_proposal(path)?;
            Ok(serde_json::json!({
                "manifest_path": path,
                "proposal_id": proposal.proposal_id,
                "rel_path": proposal.rel_path,
                "proposed_by": proposal.proposed_by,
                "canonical_agents_file": proposal.canonical_agents_file,
                "eligible_for_approval": proposal.validation_errors.is_empty(),
                "validation_errors": proposal.validation_errors,
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    println!("{}", serde_json::to_string_pretty(&proposals)?);
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let home = cli.home.unwrap_or_else(|| resolve_hsmii_home(None, None));
    match cli.command {
        Command::List => list_proposals(&home),
        Command::Keygen {
            verifier,
            signing_key_output,
            trusted_verifier_output,
        } => {
            let verifier = verifier.trim();
            anyhow::ensure!(!verifier.is_empty(), "verifier identity is required");
            require_outside_agent_home(&home, &signing_key_output, "verifier private key")?;
            require_outside_agent_home(&home, &trusted_verifier_output, "trusted-verifier policy")?;
            let mut secret = [0_u8; 32];
            use rand::RngCore;
            rand::rngs::OsRng.fill_bytes(&mut secret);
            let signing_key = SigningKey::from_bytes(&secret);
            write_new_file(
                &signing_key_output,
                format!("{}\n", BASE64.encode(signing_key.to_bytes())).as_bytes(),
                true,
            )?;
            let trusted = TrustedHygieneVerifiers {
                verifiers: vec![
                    hyper_stigmergy::personal::md_hygiene::TrustedHygieneVerifier {
                        verifier: verifier.to_string(),
                        public_key_base64: BASE64.encode(signing_key.verifying_key().as_bytes()),
                    },
                ],
            };
            let trusted_bytes = serde_json::to_vec_pretty(&trusted)?;
            write_new_file(&trusted_verifier_output, &trusted_bytes, false)?;
            println!(
                "{}\n{}",
                signing_key_output.display(),
                trusted_verifier_output.display()
            );
            Ok(())
        }
        Command::Sign {
            proposal,
            verifier,
            signing_key_file,
            output,
        } => {
            require_outside_agent_home(&home, &signing_key_file, "verifier private key")?;
            let manifest = load_proposal(&proposal)?;
            let signing_key = std::fs::read_to_string(&signing_key_file).with_context(|| {
                format!("read verifier signing key {}", signing_key_file.display())
            })?;
            let approval = sign_proposal(&manifest, &verifier, signing_key.trim())?;
            let output = output.unwrap_or_else(|| {
                proposal
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join("approval.json")
            });
            hyper_stigmergy::write_atomic(&output, &serde_json::to_vec_pretty(&approval)?)?;
            println!("{}", output.display());
            Ok(())
        }
        Command::Apply {
            proposal,
            approval,
            trusted_verifiers_file,
            backup_root,
        } => {
            require_outside_agent_home(&home, &trusted_verifiers_file, "trusted-verifier policy")?;
            require_outside_agent_home(&home, &backup_root, "mandatory backup root")?;
            let trusted: TrustedHygieneVerifiers = serde_json::from_slice(
                &std::fs::read(&trusted_verifiers_file).with_context(|| {
                    format!(
                        "read trusted verifier policy {}",
                        trusted_verifiers_file.display()
                    )
                })?,
            )?;
            let receipt =
                apply_approved_proposal(&home, &proposal, &approval, &trusted, &backup_root)?;
            println!("{}", serde_json::to_string_pretty(&receipt)?);
            Ok(())
        }
    }
}
