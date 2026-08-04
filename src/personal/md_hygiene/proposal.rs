//! Review artifacts and explicit approval for instruction-file hygiene.
//!
//! Scheduled hygiene may create these artifacts, but it never applies them.
//! Application is a separate command requiring a detached Ed25519 signature
//! from a configured verifier distinct from the autonomous proposer.

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;

pub const AUTONOMOUS_PROPOSER: &str = "instruction_hygiene_daemon";
const PROPOSAL_SCHEMA: &str = "hsm.instruction_hygiene.proposal.v1";
const APPROVAL_SCHEMA: &str = "hsm.instruction_hygiene.approval.v1";
const APPROVAL_DOMAIN: &[u8] = b"hsm.instruction_hygiene.approval.v1\0";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CanonicalInstructionProposal {
    pub schema: String,
    pub proposal_id: Uuid,
    pub rel_path: String,
    pub source_sha256: String,
    pub candidate_sha256: String,
    pub proposed_by: String,
    pub created_unix: u64,
    pub canonical_agents_file: bool,
    pub protected_rule_sha256: Vec<String>,
    pub validation_errors: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HygieneApproval {
    pub schema: String,
    pub proposal_id: Uuid,
    pub proposal_sha256: String,
    pub verifier: String,
    pub signature_base64: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustedHygieneVerifier {
    pub verifier: String,
    pub public_key_base64: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustedHygieneVerifiers {
    pub verifiers: Vec<TrustedHygieneVerifier>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposalArtifact {
    pub manifest_path: PathBuf,
    pub candidate_path: PathBuf,
    pub diff_path: PathBuf,
    pub eligible_for_approval: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HygieneApplyReceipt {
    pub proposal_id: Uuid,
    pub rel_path: String,
    pub verifier: String,
    pub source_sha256: String,
    pub candidate_sha256: String,
    pub backup_path: PathBuf,
    pub applied_unix: u64,
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn is_canonical_agents_path(rel_path: &str) -> bool {
    rel_path == "AGENTS.md" || rel_path.ends_with("/AGENTS.md")
}

fn validate_relative_path(rel_path: &str) -> Result<()> {
    let path = Path::new(rel_path);
    if rel_path.trim().is_empty() || path.is_absolute() {
        bail!("instruction proposal path must be a non-empty relative path");
    }
    if path
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        bail!("instruction proposal path contains an unsafe component: {rel_path}");
    }
    Ok(())
}

fn normalized_rule(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn looks_normative(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    [
        "must",
        "never",
        "do not",
        "don't",
        "required",
        "shall",
        "abort if",
        "cannot",
        "only when",
        "fail closed",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Extract exact load-bearing lines that an LLM proposal is not allowed to
/// delete or paraphrase. All list rules and fenced code are protected, plus
/// non-list lines carrying normative language.
pub fn protected_rules(source: &str) -> Vec<String> {
    let mut rules = BTreeSet::new();
    let mut in_fence = false;
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            rules.insert(normalized_rule(trimmed));
            continue;
        }
        let numbered = trimmed.split_once(". ").is_some_and(|(prefix, _)| {
            !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit())
        });
        if in_fence
            || trimmed.starts_with("- ")
            || trimmed.starts_with("* ")
            || numbered
            || looks_normative(trimmed)
        {
            let normalized = normalized_rule(trimmed);
            if !normalized.is_empty() {
                rules.insert(normalized);
            }
        }
    }
    rules.into_iter().collect()
}

pub fn validate_protected_rules(source: &str, candidate: &str) -> Vec<String> {
    let normalized_candidate = candidate
        .lines()
        .map(normalized_rule)
        .collect::<Vec<_>>()
        .join("\n");
    protected_rules(source)
        .into_iter()
        .filter(|rule| !normalized_candidate.lines().any(|line| line == rule))
        .map(|rule| format!("protected rule missing or changed: {rule}"))
        .collect()
}

fn full_replacement_diff(rel_path: &str, source: &str, candidate: &str) -> String {
    let mut diff = format!(
        "--- a/{rel_path}\n+++ b/{rel_path}\n@@ -1,{} +1,{} @@\n",
        source.lines().count(),
        candidate.lines().count()
    );
    for line in source.lines() {
        diff.push('-');
        diff.push_str(line);
        diff.push('\n');
    }
    for line in candidate.lines() {
        diff.push('+');
        diff.push_str(line);
        diff.push('\n');
    }
    diff
}

fn proposal_root(home: &Path) -> PathBuf {
    home.join("memory/hygiene-proposals")
}

pub fn create_review_proposal(
    home: &Path,
    rel_path: &str,
    source: &str,
    candidate: &str,
    proposed_by: &str,
    created_unix: u64,
) -> Result<ProposalArtifact> {
    validate_relative_path(rel_path)?;
    if proposed_by.trim().is_empty() {
        bail!("instruction proposal requires a proposer identity");
    }
    let proposal_id = Uuid::new_v4();
    let dir = proposal_root(home).join(proposal_id.to_string());
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("create hygiene proposal directory {}", dir.display()))?;

    let rules = protected_rules(source);
    let validation_errors = validate_protected_rules(source, candidate);
    let proposal = CanonicalInstructionProposal {
        schema: PROPOSAL_SCHEMA.to_string(),
        proposal_id,
        rel_path: rel_path.to_string(),
        source_sha256: sha256_hex(source.as_bytes()),
        candidate_sha256: sha256_hex(candidate.as_bytes()),
        proposed_by: proposed_by.trim().to_string(),
        created_unix,
        canonical_agents_file: is_canonical_agents_path(rel_path),
        protected_rule_sha256: rules
            .iter()
            .map(|rule| sha256_hex(rule.as_bytes()))
            .collect(),
        validation_errors,
    };
    let manifest_path = dir.join("proposal.json");
    let candidate_path = dir.join("candidate.md");
    let diff_path = dir.join("proposal.diff");
    crate::fs_atomic::write_atomic(&candidate_path, candidate.as_bytes())?;
    crate::fs_atomic::write_atomic(
        &diff_path,
        full_replacement_diff(rel_path, source, candidate).as_bytes(),
    )?;
    crate::fs_atomic::write_atomic(&manifest_path, &serde_json::to_vec_pretty(&proposal)?)?;

    Ok(ProposalArtifact {
        manifest_path,
        candidate_path,
        diff_path,
        eligible_for_approval: proposal.validation_errors.is_empty(),
    })
}

pub fn load_proposal(path: &Path) -> Result<CanonicalInstructionProposal> {
    let proposal: CanonicalInstructionProposal = serde_json::from_slice(
        &std::fs::read(path).with_context(|| format!("read proposal {}", path.display()))?,
    )?;
    if proposal.schema != PROPOSAL_SCHEMA {
        bail!("unsupported hygiene proposal schema `{}`", proposal.schema);
    }
    validate_relative_path(&proposal.rel_path)?;
    Ok(proposal)
}

pub fn proposal_sha256(proposal: &CanonicalInstructionProposal) -> Result<String> {
    Ok(sha256_hex(&serde_json::to_vec(proposal)?))
}

fn approval_payload(proposal_sha256: &str) -> Vec<u8> {
    let mut payload = APPROVAL_DOMAIN.to_vec();
    payload.extend_from_slice(proposal_sha256.as_bytes());
    payload
}

pub fn sign_proposal(
    proposal: &CanonicalInstructionProposal,
    verifier: &str,
    signing_key_base64: &str,
) -> Result<HygieneApproval> {
    let verifier = verifier.trim();
    if verifier.is_empty() {
        bail!("verifier identity is required");
    }
    if verifier.eq_ignore_ascii_case(proposal.proposed_by.trim()) {
        bail!("separate verifier required: proposer cannot approve its own proposal");
    }
    if !proposal.validation_errors.is_empty() {
        bail!("proposal failed protected-rule validation and cannot be approved");
    }
    let key_bytes: [u8; 32] = BASE64
        .decode(signing_key_base64.trim())
        .context("decode verifier signing key")?
        .try_into()
        .map_err(|_| anyhow!("verifier signing key must be 32 bytes"))?;
    let proposal_sha256 = proposal_sha256(proposal)?;
    let signature = SigningKey::from_bytes(&key_bytes).sign(&approval_payload(&proposal_sha256));
    Ok(HygieneApproval {
        schema: APPROVAL_SCHEMA.to_string(),
        proposal_id: proposal.proposal_id,
        proposal_sha256,
        verifier: verifier.to_string(),
        signature_base64: BASE64.encode(signature.to_bytes()),
    })
}

fn verify_approval(
    proposal: &CanonicalInstructionProposal,
    approval: &HygieneApproval,
    trusted: &TrustedHygieneVerifiers,
) -> Result<()> {
    if approval.schema != APPROVAL_SCHEMA || approval.proposal_id != proposal.proposal_id {
        bail!("approval is not bound to this hygiene proposal");
    }
    if approval.verifier.trim().is_empty()
        || approval
            .verifier
            .eq_ignore_ascii_case(proposal.proposed_by.trim())
    {
        bail!("separate verifier required");
    }
    let digest = proposal_sha256(proposal)?;
    if approval.proposal_sha256 != digest {
        bail!("approval proposal hash mismatch");
    }
    let verifier = trusted
        .verifiers
        .iter()
        .find(|candidate| candidate.verifier == approval.verifier)
        .ok_or_else(|| anyhow!("verifier `{}` is not trusted", approval.verifier))?;
    let public_key: [u8; 32] = BASE64
        .decode(verifier.public_key_base64.trim())
        .context("decode trusted verifier public key")?
        .try_into()
        .map_err(|_| anyhow!("trusted verifier public key must be 32 bytes"))?;
    let signature: [u8; 64] = BASE64
        .decode(approval.signature_base64.trim())
        .context("decode hygiene approval signature")?
        .try_into()
        .map_err(|_| anyhow!("hygiene approval signature must be 64 bytes"))?;
    VerifyingKey::from_bytes(&public_key)?
        .verify(
            &approval_payload(&digest),
            &Signature::from_bytes(&signature),
        )
        .context("invalid hygiene approval signature")
}

fn safe_target(home: &Path, rel_path: &str) -> Result<PathBuf> {
    validate_relative_path(rel_path)?;
    let canonical_home = home.canonicalize()?;
    let target = home.join(rel_path);
    let meta = std::fs::symlink_metadata(&target)
        .with_context(|| format!("inspect instruction target {}", target.display()))?;
    if !meta.file_type().is_file() {
        bail!("instruction target must be a regular file");
    }
    let canonical_target = target.canonicalize()?;
    if !canonical_target.starts_with(&canonical_home) {
        bail!("instruction target escapes agent home");
    }
    Ok(target)
}

pub fn apply_approved_proposal(
    home: &Path,
    manifest_path: &Path,
    approval_path: &Path,
    trusted: &TrustedHygieneVerifiers,
    backup_root: &Path,
) -> Result<HygieneApplyReceipt> {
    let proposal = load_proposal(manifest_path)?;
    let approval: HygieneApproval = serde_json::from_slice(
        &std::fs::read(approval_path)
            .with_context(|| format!("read approval {}", approval_path.display()))?,
    )?;
    verify_approval(&proposal, &approval, trusted)?;

    let target = safe_target(home, &proposal.rel_path)?;
    let source = std::fs::read(&target)?;
    if sha256_hex(&source) != proposal.source_sha256 {
        bail!("instruction source changed after proposal; fresh review required");
    }
    let candidate_path = manifest_path
        .parent()
        .ok_or_else(|| anyhow!("proposal manifest has no parent directory"))?
        .join("candidate.md");
    let candidate = std::fs::read(&candidate_path)?;
    if sha256_hex(&candidate) != proposal.candidate_sha256 {
        bail!("hygiene candidate hash mismatch");
    }
    let source_text = std::str::from_utf8(&source).context("instruction source is not UTF-8")?;
    let candidate_text =
        std::str::from_utf8(&candidate).context("instruction candidate is not UTF-8")?;
    let errors = validate_protected_rules(source_text, candidate_text);
    if !errors.is_empty() || !proposal.validation_errors.is_empty() {
        bail!("protected-rule validation failed: {}", errors.join("; "));
    }

    let canonical_home = home.canonicalize()?;
    let canonical_backup_root = backup_root
        .canonicalize()
        .with_context(|| format!("resolve mandatory backup root {}", backup_root.display()))?;
    if !canonical_backup_root.is_dir() || canonical_backup_root.starts_with(&canonical_home) {
        bail!("mandatory backup root must be an existing operator-controlled directory outside the agent home");
    }
    let backup_path = canonical_backup_root.join(format!("{}.bak", proposal.proposal_id));
    let mut backup = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&backup_path)
        .with_context(|| format!("create mandatory backup {}", backup_path.display()))?;
    backup.write_all(&source)?;
    backup.sync_all()?;
    drop(backup);
    if sha256_hex(&std::fs::read(&backup_path)?) != proposal.source_sha256 {
        bail!("mandatory hygiene backup verification failed");
    }

    let receipt = HygieneApplyReceipt {
        proposal_id: proposal.proposal_id,
        rel_path: proposal.rel_path,
        verifier: approval.verifier,
        source_sha256: proposal.source_sha256,
        candidate_sha256: proposal.candidate_sha256,
        backup_path,
        applied_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    };
    let receipt_path = manifest_path
        .parent()
        .expect("validated proposal parent")
        .join("applied.json");
    crate::fs_atomic::write_atomic(&target, &candidate)?;
    if let Err(receipt_error) =
        crate::fs_atomic::write_atomic(&receipt_path, &serde_json::to_vec_pretty(&receipt)?)
    {
        if let Err(rollback_error) = crate::fs_atomic::write_atomic(&target, &source) {
            bail!(
                "instruction was replaced but receipt persistence failed ({receipt_error}) and rollback failed ({rollback_error}); restore {}",
                receipt.backup_path.display()
            );
        }
        bail!(
            "receipt persistence failed; instruction replacement was rolled back: {receipt_error}"
        );
    }
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signing_key() -> SigningKey {
        SigningKey::from_bytes(&[9_u8; 32])
    }

    fn trusted() -> TrustedHygieneVerifiers {
        TrustedHygieneVerifiers {
            verifiers: vec![TrustedHygieneVerifier {
                verifier: "reviewer-b".into(),
                public_key_base64: BASE64.encode(signing_key().verifying_key().as_bytes()),
            }],
        }
    }

    fn source() -> &'static str {
        "# Agent\n\n## Rules\n- Never claim a test passed unless it ran.\n\nHelpful prose.\n"
    }

    fn candidate() -> &'static str {
        "# Agent\n\n## Rules\n- Never claim a test passed unless it ran.\n"
    }

    fn approval_for(path: &Path) -> HygieneApproval {
        let proposal = load_proposal(path).unwrap();
        sign_proposal(
            &proposal,
            "reviewer-b",
            &BASE64.encode(signing_key().to_bytes()),
        )
        .unwrap()
    }

    #[test]
    fn canonical_agents_proposal_never_changes_source() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("memory")).unwrap();
        std::fs::write(tmp.path().join("AGENTS.md"), source()).unwrap();
        let artifact = create_review_proposal(
            tmp.path(),
            "AGENTS.md",
            source(),
            candidate(),
            AUTONOMOUS_PROPOSER,
            1,
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("AGENTS.md")).unwrap(),
            source()
        );
        assert!(artifact.diff_path.exists());
        assert!(artifact.eligible_for_approval);
    }

    #[test]
    fn protected_rule_loss_cannot_be_approved() {
        let tmp = tempfile::tempdir().unwrap();
        let artifact = create_review_proposal(
            tmp.path(),
            "AGENTS.md",
            source(),
            "# Agent\n",
            AUTONOMOUS_PROPOSER,
            1,
        )
        .unwrap();
        assert!(!artifact.eligible_for_approval);
        let proposal = load_proposal(&artifact.manifest_path).unwrap();
        assert!(sign_proposal(
            &proposal,
            "reviewer-b",
            &BASE64.encode(signing_key().to_bytes())
        )
        .is_err());
    }

    #[test]
    fn proposer_cannot_self_approve() {
        let tmp = tempfile::tempdir().unwrap();
        let artifact = create_review_proposal(
            tmp.path(),
            "AGENTS.md",
            source(),
            candidate(),
            AUTONOMOUS_PROPOSER,
            1,
        )
        .unwrap();
        let proposal = load_proposal(&artifact.manifest_path).unwrap();
        assert!(sign_proposal(
            &proposal,
            AUTONOMOUS_PROPOSER,
            &BASE64.encode(signing_key().to_bytes())
        )
        .is_err());
    }

    #[test]
    fn stale_or_tampered_proposal_fails_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let backups = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("memory")).unwrap();
        std::fs::write(tmp.path().join("AGENTS.md"), source()).unwrap();
        let artifact = create_review_proposal(
            tmp.path(),
            "AGENTS.md",
            source(),
            candidate(),
            AUTONOMOUS_PROPOSER,
            1,
        )
        .unwrap();
        let approval = approval_for(&artifact.manifest_path);
        let approval_path = artifact
            .manifest_path
            .parent()
            .unwrap()
            .join("approval.json");
        crate::fs_atomic::write_atomic(&approval_path, &serde_json::to_vec(&approval).unwrap())
            .unwrap();
        std::fs::write(&artifact.candidate_path, "tampered").unwrap();
        assert!(apply_approved_proposal(
            tmp.path(),
            &artifact.manifest_path,
            &approval_path,
            &trusted(),
            backups.path()
        )
        .is_err());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("AGENTS.md")).unwrap(),
            source()
        );
    }

    #[test]
    fn source_drift_requires_a_fresh_proposal() {
        let tmp = tempfile::tempdir().unwrap();
        let backups = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("memory")).unwrap();
        std::fs::write(tmp.path().join("AGENTS.md"), source()).unwrap();
        let artifact = create_review_proposal(
            tmp.path(),
            "AGENTS.md",
            source(),
            candidate(),
            AUTONOMOUS_PROPOSER,
            1,
        )
        .unwrap();
        let approval = approval_for(&artifact.manifest_path);
        let approval_path = artifact
            .manifest_path
            .parent()
            .unwrap()
            .join("approval.json");
        crate::fs_atomic::write_atomic(&approval_path, &serde_json::to_vec(&approval).unwrap())
            .unwrap();
        std::fs::write(tmp.path().join("AGENTS.md"), "human changed the rules\n").unwrap();
        assert!(apply_approved_proposal(
            tmp.path(),
            &artifact.manifest_path,
            &approval_path,
            &trusted(),
            backups.path()
        )
        .is_err());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("AGENTS.md")).unwrap(),
            "human changed the rules\n"
        );
    }

    #[test]
    fn signature_from_untrusted_verifier_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let backups = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("memory")).unwrap();
        std::fs::write(tmp.path().join("AGENTS.md"), source()).unwrap();
        let artifact = create_review_proposal(
            tmp.path(),
            "AGENTS.md",
            source(),
            candidate(),
            AUTONOMOUS_PROPOSER,
            1,
        )
        .unwrap();
        let approval = approval_for(&artifact.manifest_path);
        let approval_path = artifact
            .manifest_path
            .parent()
            .unwrap()
            .join("approval.json");
        crate::fs_atomic::write_atomic(&approval_path, &serde_json::to_vec(&approval).unwrap())
            .unwrap();
        let no_trusted_verifiers = TrustedHygieneVerifiers { verifiers: vec![] };
        assert!(apply_approved_proposal(
            tmp.path(),
            &artifact.manifest_path,
            &approval_path,
            &no_trusted_verifiers,
            backups.path()
        )
        .is_err());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("AGENTS.md")).unwrap(),
            source()
        );
    }

    #[test]
    fn backup_failure_prevents_replacement() {
        let tmp = tempfile::tempdir().unwrap();
        let invalid_backup_parent = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("memory")).unwrap();
        std::fs::write(tmp.path().join("AGENTS.md"), source()).unwrap();
        let artifact = create_review_proposal(
            tmp.path(),
            "AGENTS.md",
            source(),
            candidate(),
            AUTONOMOUS_PROPOSER,
            1,
        )
        .unwrap();
        let approval = approval_for(&artifact.manifest_path);
        let approval_path = artifact
            .manifest_path
            .parent()
            .unwrap()
            .join("approval.json");
        crate::fs_atomic::write_atomic(&approval_path, &serde_json::to_vec(&approval).unwrap())
            .unwrap();
        let invalid_backup_root = invalid_backup_parent.path().join("not-a-directory");
        std::fs::write(&invalid_backup_root, "blocking file").unwrap();
        assert!(apply_approved_proposal(
            tmp.path(),
            &artifact.manifest_path,
            &approval_path,
            &trusted(),
            &invalid_backup_root
        )
        .is_err());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("AGENTS.md")).unwrap(),
            source()
        );
    }

    #[test]
    fn backup_inside_agent_home_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let backup_root = tmp.path().join("agent-controlled-backups");
        std::fs::create_dir_all(tmp.path().join("memory")).unwrap();
        std::fs::create_dir_all(&backup_root).unwrap();
        std::fs::write(tmp.path().join("AGENTS.md"), source()).unwrap();
        let artifact = create_review_proposal(
            tmp.path(),
            "AGENTS.md",
            source(),
            candidate(),
            AUTONOMOUS_PROPOSER,
            1,
        )
        .unwrap();
        let approval = approval_for(&artifact.manifest_path);
        let approval_path = artifact
            .manifest_path
            .parent()
            .unwrap()
            .join("approval.json");
        crate::fs_atomic::write_atomic(&approval_path, &serde_json::to_vec(&approval).unwrap())
            .unwrap();
        assert!(apply_approved_proposal(
            tmp.path(),
            &artifact.manifest_path,
            &approval_path,
            &trusted(),
            &backup_root
        )
        .is_err());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("AGENTS.md")).unwrap(),
            source()
        );
    }

    #[cfg(unix)]
    #[test]
    fn receipt_persistence_failure_rolls_back_replacement() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let backups = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("memory")).unwrap();
        std::fs::write(tmp.path().join("AGENTS.md"), source()).unwrap();
        let artifact = create_review_proposal(
            tmp.path(),
            "AGENTS.md",
            source(),
            candidate(),
            AUTONOMOUS_PROPOSER,
            1,
        )
        .unwrap();
        let approval = approval_for(&artifact.manifest_path);
        let proposal_dir = artifact.manifest_path.parent().unwrap();
        let approval_path = proposal_dir.join("approval.json");
        crate::fs_atomic::write_atomic(&approval_path, &serde_json::to_vec(&approval).unwrap())
            .unwrap();

        let original_permissions = std::fs::metadata(proposal_dir).unwrap().permissions();
        let mut read_only = original_permissions.clone();
        read_only.set_mode(0o500);
        std::fs::set_permissions(proposal_dir, read_only).unwrap();
        let result = apply_approved_proposal(
            tmp.path(),
            &artifact.manifest_path,
            &approval_path,
            &trusted(),
            backups.path(),
        );
        std::fs::set_permissions(proposal_dir, original_permissions).unwrap();

        assert!(result.is_err());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("AGENTS.md")).unwrap(),
            source()
        );
        assert!(!proposal_dir.join("applied.json").exists());
    }

    #[test]
    fn valid_separate_signature_applies_after_verified_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let backups = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("memory")).unwrap();
        std::fs::write(tmp.path().join("AGENTS.md"), source()).unwrap();
        let artifact = create_review_proposal(
            tmp.path(),
            "AGENTS.md",
            source(),
            candidate(),
            AUTONOMOUS_PROPOSER,
            1,
        )
        .unwrap();
        let approval = approval_for(&artifact.manifest_path);
        let approval_path = artifact
            .manifest_path
            .parent()
            .unwrap()
            .join("approval.json");
        crate::fs_atomic::write_atomic(&approval_path, &serde_json::to_vec(&approval).unwrap())
            .unwrap();
        let receipt = apply_approved_proposal(
            tmp.path(),
            &artifact.manifest_path,
            &approval_path,
            &trusted(),
            backups.path(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("AGENTS.md")).unwrap(),
            candidate()
        );
        assert_eq!(
            std::fs::read_to_string(receipt.backup_path).unwrap(),
            source()
        );
    }
}
