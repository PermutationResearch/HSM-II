//! Deterministic admission policy for governed company memory writes.
//!
//! The policy evaluates hashes and stable references, never raw memory bodies.
//! Callers remain responsible for hashing content and source locators before
//! constructing a request, and for persisting the resulting append-only receipt.

use std::collections::BTreeMap;

pub const MIN_CONSOLIDATION_PARENTS: usize = 2;
pub const MAX_CONSOLIDATION_PARENTS: usize = 64;

/// Code-path provenance identifies generated/imported claims. Source labels
/// alone never confer verification; these paths must retain a candidate until
/// settled evidence is replayed by the publication boundary.
pub fn requires_evidence_review(
    source_type: Option<&str>,
    source: &str,
    source_uri: Option<&str>,
) -> bool {
    matches!(source_type, Some("task_completion" | "trace" | "import"))
        || matches!(
            source,
            "roodb_promotion" | "self_improvement" | "context_repo:snapshot"
        )
        || source_uri
            .is_some_and(|uri| uri.starts_with("ladybug://") || uri.starts_with("roodb://"))
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct TenantId(pub String);

impl TenantId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

impl From<&str> for TenantId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for TenantId {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MemoryId(pub String);

impl MemoryId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

impl From<&str> for MemoryId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for MemoryId {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ContentHash(pub String);

impl ContentHash {
    pub fn new(value: impl AsRef<str>) -> Self {
        Self(value.as_ref().trim().to_ascii_lowercase())
    }
}

impl From<&str> for ContentHash {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for ContentHash {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SourceHash(pub String);

impl SourceHash {
    pub fn new(value: impl AsRef<str>) -> Self {
        Self(value.as_ref().trim().to_ascii_lowercase())
    }
}

impl From<&str> for SourceHash {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for SourceHash {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

/// Stable entity identity. `key_hash` is a digest, not a raw customer key.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct EntityKey {
    pub entity_type: String,
    pub key_hash: String,
}

impl EntityKey {
    pub fn new(entity_type: impl AsRef<str>, key_hash: impl AsRef<str>) -> Self {
        Self {
            entity_type: entity_type.as_ref().trim().to_ascii_lowercase(),
            key_hash: key_hash.as_ref().trim().to_ascii_lowercase(),
        }
    }

    fn is_valid(&self) -> bool {
        !self.entity_type.is_empty() && !self.key_hash.is_empty()
    }
}

/// Bounded source trust score. Values above 100 are clamped at construction.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SourceAuthority(u8);

impl SourceAuthority {
    pub fn new(value: u8) -> Self {
        Self(value.min(100))
    }

    pub fn value(self) -> u8 {
        self.0
    }
}

/// Required writer and source provenance. Optional fields permit a rejected
/// request to receive a receipt explaining which provenance was absent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmissionProvenance {
    pub source_type: Option<String>,
    pub source_hash: Option<SourceHash>,
    pub writer_id: Option<String>,
    pub writer_policy_version: Option<String>,
    pub source_authority: Option<SourceAuthority>,
    /// The agent run whose write produced this candidate, when there is one.
    /// Copied onto the receipt so memory admission joins the run's "why" view.
    pub run_id: Option<String>,
}

impl AdmissionProvenance {
    pub fn complete(
        source_type: impl Into<String>,
        source_hash: impl Into<SourceHash>,
        writer_id: impl Into<String>,
        writer_policy_version: impl Into<String>,
        source_authority: SourceAuthority,
    ) -> Self {
        Self {
            source_type: Some(source_type.into()),
            source_hash: Some(source_hash.into()),
            writer_id: Some(writer_id.into()),
            writer_policy_version: Some(writer_policy_version.into()),
            source_authority: Some(source_authority),
            run_id: None,
        }
    }

    #[must_use]
    pub fn run(mut self, run_id: Option<impl Into<String>>) -> Self {
        self.run_id = run_id.map(Into::into);
        self
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConflictEvidence {
    /// Candidate was fetched for comparison but no contradiction was asserted.
    None,
    /// Deterministic domain logic proved mutually incompatible claims.
    ObviousConflict,
    /// A model or heuristic detected a possible contradiction that needs review.
    AmbiguousContradiction,
}

/// Existing memory selected by a bounded duplicate/conflict search.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExistingMemoryCandidate {
    pub tenant_id: TenantId,
    pub memory_id: MemoryId,
    pub entity: Option<EntityKey>,
    pub content_hash: ContentHash,
    pub source_hash: SourceHash,
    pub source_authority: SourceAuthority,
    pub conflict_evidence: ConflictEvidence,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ConsolidationParent {
    pub tenant_id: TenantId,
    pub memory_id: MemoryId,
    pub content_hash: ContentHash,
}

impl ConsolidationParent {
    pub fn new(
        tenant_id: impl Into<TenantId>,
        memory_id: impl Into<MemoryId>,
        content_hash: impl Into<ContentHash>,
    ) -> Self {
        Self {
            tenant_id: tenant_id.into(),
            memory_id: memory_id.into(),
            content_hash: content_hash.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConsolidationInput {
    pub method: String,
    /// Canonical parent count requested by the trusted persistence adapter.
    /// A mismatch means at least one requested parent was not verified.
    pub expected_parent_count: usize,
    pub parents: Vec<ConsolidationParent>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmissionRequest {
    /// Idempotency identity supplied by the caller and copied into the receipt.
    pub candidate_id: String,
    pub tenant_id: TenantId,
    pub entity: Option<EntityKey>,
    pub content_hash: Option<ContentHash>,
    pub provenance: AdmissionProvenance,
    pub consolidation: Option<ConsolidationInput>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmissionPolicy {
    pub policy_version: String,
    /// Minimum candidate authority that may replace an older same-key fact.
    pub trusted_supersession_authority: SourceAuthority,
}

impl Default for AdmissionPolicy {
    fn default() -> Self {
        Self {
            policy_version: "hsm.memory-admission.v1".into(),
            trusted_supersession_authority: SourceAuthority::new(80),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdmissionAction {
    Admit,
    Quarantine,
    Merge,
    Supersede,
    Contradict,
    Reject,
}

impl AdmissionAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admit => "admit",
            Self::Quarantine => "quarantine",
            Self::Merge => "merge",
            Self::Supersede => "supersede",
            Self::Contradict => "contradict",
            Self::Reject => "reject",
        }
    }
}

/// Receipt-safe lineage: stable IDs and digests only, never parent bodies.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConsolidationLineage {
    pub method: String,
    pub parents: Vec<ConsolidationParent>,
}

/// Serializable receipt model. It intentionally contains no title, body,
/// excerpt, source URI, or arbitrary metadata field into which raw body text
/// could be copied.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmissionReceipt {
    pub receipt_schema: &'static str,
    pub candidate_id: String,
    pub tenant_id: TenantId,
    pub action: AdmissionAction,
    pub reason_code: String,
    pub requires_human_review: bool,
    pub policy_version: String,
    pub writer_policy_version: Option<String>,
    pub source_type: Option<String>,
    pub writer_id: Option<String>,
    pub entity: Option<EntityKey>,
    pub content_hash: Option<ContentHash>,
    pub source_hash: Option<SourceHash>,
    pub source_authority: Option<SourceAuthority>,
    pub target_memory_ids: Vec<MemoryId>,
    pub evaluated_candidate_ids: Vec<MemoryId>,
    pub ignored_foreign_candidates: usize,
    pub consolidation_lineage: Option<ConsolidationLineage>,
    /// The run that asked, from the request provenance. `None` for operator
    /// and import writes.
    pub run_id: Option<String>,
}

/// Evaluate a candidate against a bounded set of duplicate/conflict candidates.
///
/// Precedence is fail-closed provenance/lineage validation, exact duplicate
/// merge, ambiguous-conflict quarantine, trusted supersession, explicit
/// contradiction, then ordinary admission. All candidate ordering is stable.
pub fn evaluate_admission(
    policy: &AdmissionPolicy,
    request: &AdmissionRequest,
    existing: &[ExistingMemoryCandidate],
) -> AdmissionReceipt {
    let mut receipt = base_receipt(policy, request);

    let missing = missing_provenance(request);
    if !missing.is_empty() {
        receipt.action = AdmissionAction::Reject;
        receipt.reason_code = format!("missing_provenance:{}", missing.join(","));
        return receipt;
    }
    if policy.policy_version.trim().is_empty() {
        receipt.action = AdmissionAction::Reject;
        receipt.reason_code = "invalid_policy_version".into();
        return receipt;
    }
    if let Some(entity) = &request.entity {
        if !entity.is_valid() {
            receipt.action = AdmissionAction::Reject;
            receipt.reason_code = "invalid_entity_key".into();
            return receipt;
        }
    }

    match normalized_lineage(request) {
        Ok(lineage) => receipt.consolidation_lineage = lineage,
        Err(reason) => {
            receipt.action = AdmissionAction::Reject;
            receipt.reason_code = reason.into();
            return receipt;
        }
    }

    let mut local: Vec<&ExistingMemoryCandidate> = existing
        .iter()
        .filter(|candidate| {
            if candidate.tenant_id == request.tenant_id {
                true
            } else {
                receipt.ignored_foreign_candidates += 1;
                false
            }
        })
        .collect();
    local.sort_by(|left, right| left.memory_id.cmp(&right.memory_id));
    receipt.evaluated_candidate_ids = local
        .iter()
        .map(|candidate| candidate.memory_id.clone())
        .collect();

    let content_hash = request
        .content_hash
        .as_ref()
        .expect("validated content hash must exist");
    let source_hash = request
        .provenance
        .source_hash
        .as_ref()
        .expect("validated source hash must exist");
    let same_identity = |candidate: &&ExistingMemoryCandidate| {
        request.entity.is_some() && candidate.entity.as_ref() == request.entity.as_ref()
    };

    let duplicate = local.iter().find(|candidate| {
        candidate.content_hash == *content_hash
            && (same_identity(candidate) || candidate.source_hash == *source_hash)
    });
    if let Some(duplicate) = duplicate {
        receipt.action = AdmissionAction::Merge;
        receipt.reason_code = "exact_content_duplicate".into();
        receipt.target_memory_ids = vec![duplicate.memory_id.clone()];
        return receipt;
    }

    let same_key: Vec<&&ExistingMemoryCandidate> = local
        .iter()
        .filter(|candidate| same_identity(candidate))
        .collect();
    let ambiguous: Vec<MemoryId> = same_key
        .iter()
        .filter(|candidate| candidate.conflict_evidence == ConflictEvidence::AmbiguousContradiction)
        .map(|candidate| candidate.memory_id.clone())
        .collect();
    if !ambiguous.is_empty() {
        receipt.action = AdmissionAction::Quarantine;
        receipt.reason_code = "ambiguous_contradiction_requires_review".into();
        receipt.requires_human_review = true;
        receipt.target_memory_ids = ambiguous;
        return receipt;
    }

    let conflicting: Vec<&&ExistingMemoryCandidate> = same_key
        .into_iter()
        .filter(|candidate| candidate.conflict_evidence != ConflictEvidence::AmbiguousContradiction)
        .collect();
    if !conflicting.is_empty() {
        let candidate_authority = request
            .provenance
            .source_authority
            .expect("validated source authority must exist");
        let dominates = candidate_authority >= policy.trusted_supersession_authority
            && conflicting
                .iter()
                .all(|candidate| candidate_authority >= candidate.source_authority);
        // Ambiguity is derived here, not asserted by the writer: a conflicting
        // claim at the same trusted authority tier from a DIFFERENT source
        // pipeline gives the arbitrator no basis to pick a winner, so the
        // decision escalates to human review regardless of what the incoming
        // request tagged. Same-pipeline equal-authority writes remain the
        // ordinary supersession flow.
        let candidate_source_hash = request.provenance.source_hash.as_ref();
        let equal_trusted_cross_source: Vec<MemoryId> = conflicting
            .iter()
            .filter(|candidate| {
                candidate.source_authority == candidate_authority
                    && candidate.source_authority >= policy.trusted_supersession_authority
                    && candidate_source_hash != Some(&candidate.source_hash)
            })
            .map(|candidate| candidate.memory_id.clone())
            .collect();
        if !equal_trusted_cross_source.is_empty() {
            receipt.action = AdmissionAction::Quarantine;
            receipt.reason_code = "equal_authority_contradiction_requires_review".into();
            receipt.requires_human_review = true;
            receipt.target_memory_ids = equal_trusted_cross_source;
            return receipt;
        }
        receipt.target_memory_ids = conflicting
            .iter()
            .map(|candidate| candidate.memory_id.clone())
            .collect();
        if dominates {
            receipt.action = AdmissionAction::Supersede;
            receipt.reason_code = "trusted_same_key_compatible_authority".into();
        } else {
            receipt.action = AdmissionAction::Contradict;
            receipt.reason_code = "obvious_conflict_without_authority_dominance".into();
        }
        return receipt;
    }

    receipt.action = AdmissionAction::Admit;
    receipt.reason_code = if receipt.consolidation_lineage.is_some() {
        "consolidation_with_verified_lineage".into()
    } else {
        "novel_supported_memory".into()
    };
    receipt
}

fn base_receipt(policy: &AdmissionPolicy, request: &AdmissionRequest) -> AdmissionReceipt {
    AdmissionReceipt {
        receipt_schema: "hsm.memory-admission-receipt.v1",
        candidate_id: request.candidate_id.clone(),
        tenant_id: request.tenant_id.clone(),
        action: AdmissionAction::Reject,
        reason_code: "unevaluated".into(),
        requires_human_review: false,
        policy_version: policy.policy_version.clone(),
        writer_policy_version: request.provenance.writer_policy_version.clone(),
        source_type: request.provenance.source_type.clone(),
        writer_id: request.provenance.writer_id.clone(),
        entity: request.entity.clone(),
        content_hash: request.content_hash.clone(),
        source_hash: request.provenance.source_hash.clone(),
        source_authority: request.provenance.source_authority,
        target_memory_ids: Vec::new(),
        evaluated_candidate_ids: Vec::new(),
        ignored_foreign_candidates: 0,
        consolidation_lineage: None,
        run_id: request.provenance.run_id.clone(),
    }
}

fn missing_provenance(request: &AdmissionRequest) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if request.candidate_id.trim().is_empty() {
        missing.push("candidate_id");
    }
    if request
        .content_hash
        .as_ref()
        .is_none_or(|hash| hash.0.trim().is_empty())
    {
        missing.push("content_hash");
    }
    if request
        .provenance
        .source_type
        .as_deref()
        .is_none_or(|value| value.trim().is_empty())
    {
        missing.push("source_type");
    }
    if request
        .provenance
        .source_hash
        .as_ref()
        .is_none_or(|hash| hash.0.trim().is_empty())
    {
        missing.push("source_hash");
    }
    if request
        .provenance
        .writer_id
        .as_deref()
        .is_none_or(|value| value.trim().is_empty())
    {
        missing.push("writer_id");
    }
    if request
        .provenance
        .writer_policy_version
        .as_deref()
        .is_none_or(|value| value.trim().is_empty())
    {
        missing.push("writer_policy_version");
    }
    if request.provenance.source_authority.is_none() {
        missing.push("source_authority");
    }
    missing
}

fn normalized_lineage(
    request: &AdmissionRequest,
) -> Result<Option<ConsolidationLineage>, &'static str> {
    let Some(input) = &request.consolidation else {
        return Ok(None);
    };
    if input.method.trim().is_empty() {
        return Err("invalid_consolidation_method");
    }
    if !(MIN_CONSOLIDATION_PARENTS..=MAX_CONSOLIDATION_PARENTS)
        .contains(&input.expected_parent_count)
    {
        return Err("invalid_consolidation_parent_count");
    }
    if input
        .parents
        .iter()
        .any(|parent| parent.tenant_id != request.tenant_id)
    {
        return Err("cross_tenant_consolidation_lineage");
    }
    if input.parents.iter().any(|parent| {
        parent.memory_id.0.trim().is_empty() || parent.content_hash.0.trim().is_empty()
    }) {
        return Err("invalid_consolidation_parent");
    }
    let mut parent_hashes: BTreeMap<MemoryId, ContentHash> = BTreeMap::new();
    for parent in &input.parents {
        if let Some(previous) =
            parent_hashes.insert(parent.memory_id.clone(), parent.content_hash.clone())
        {
            if previous != parent.content_hash {
                return Err("conflicting_consolidation_parent_hash");
            }
        }
    }
    if parent_hashes.len() != input.expected_parent_count {
        return Err("unverified_consolidation_parent");
    }
    let parents = parent_hashes
        .into_iter()
        .map(|(memory_id, content_hash)| ConsolidationParent {
            tenant_id: request.tenant_id.clone(),
            memory_id,
            content_hash,
        })
        .collect();
    Ok(Some(ConsolidationLineage {
        method: input.method.trim().to_ascii_lowercase(),
        parents,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_and_imported_claims_require_evidence_review_but_manual_notes_remain_asserted() {
        for (kind, source, uri) in [
            (Some("task_completion"), "task_completion", None),
            (Some("trace"), "trace2skill", None),
            (Some("import"), "customer-bundle", None),
            (Some("api"), "roodb_promotion", Some("roodb://skills/1")),
            (
                Some("file"),
                "caller-provided-label",
                Some("ladybug://beliefs/1"),
            ),
            (Some("api"), "self_improvement", None),
            (None, "context_repo:snapshot", None),
        ] {
            assert!(
                requires_evidence_review(kind, source, uri),
                "unreviewed claim escaped candidate retention: {source}"
            );
        }
        assert!(
            !requires_evidence_review(None, "human", None),
            "ordinary manual notes remain asserted and usable"
        );
    }

    fn request() -> AdmissionRequest {
        AdmissionRequest {
            candidate_id: "candidate-1".into(),
            tenant_id: TenantId::new("tenant-a"),
            entity: Some(EntityKey::new("project", "sha256:project-alpha")),
            content_hash: Some(ContentHash::new("sha256:new-content")),
            provenance: AdmissionProvenance::complete(
                "api",
                SourceHash::new("sha256:source-a"),
                "agent:researcher",
                "writer-policy-v3",
                SourceAuthority::new(90),
            ),
            consolidation: None,
        }
    }

    fn existing(
        tenant: &str,
        id: &str,
        content_hash: &str,
        authority: u8,
        evidence: ConflictEvidence,
    ) -> ExistingMemoryCandidate {
        ExistingMemoryCandidate {
            tenant_id: TenantId::new(tenant),
            memory_id: MemoryId::new(id),
            entity: Some(EntityKey::new("project", "sha256:project-alpha")),
            content_hash: ContentHash::new(content_hash),
            source_hash: SourceHash::new("sha256:old-source"),
            source_authority: SourceAuthority::new(authority),
            conflict_evidence: evidence,
        }
    }

    #[test]
    fn exact_duplicate_merges_into_stable_existing_target() {
        let req = request();
        let candidates = vec![
            existing(
                "tenant-a",
                "memory-z",
                "sha256:new-content",
                50,
                ConflictEvidence::None,
            ),
            existing(
                "tenant-a",
                "memory-a",
                "sha256:new-content",
                50,
                ConflictEvidence::None,
            ),
        ];

        let receipt = evaluate_admission(&AdmissionPolicy::default(), &req, &candidates);

        assert_eq!(receipt.action, AdmissionAction::Merge);
        assert_eq!(receipt.target_memory_ids, vec![MemoryId::new("memory-a")]);
        assert!(!receipt.requires_human_review);
    }

    #[test]
    fn trusted_same_key_fact_supersedes_lower_authority_conflict() {
        let receipt = evaluate_admission(
            &AdmissionPolicy::default(),
            &request(),
            &[existing(
                "tenant-a",
                "memory-old",
                "sha256:old-content",
                60,
                ConflictEvidence::ObviousConflict,
            )],
        );

        assert_eq!(receipt.action, AdmissionAction::Supersede);
        assert_eq!(receipt.target_memory_ids, vec![MemoryId::new("memory-old")]);
    }

    #[test]
    fn ambiguous_contradiction_is_quarantined_and_escalated() {
        let receipt = evaluate_admission(
            &AdmissionPolicy::default(),
            &request(),
            &[existing(
                "tenant-a",
                "memory-uncertain",
                "sha256:other-content",
                95,
                ConflictEvidence::AmbiguousContradiction,
            )],
        );

        assert_eq!(receipt.action, AdmissionAction::Quarantine);
        assert!(receipt.requires_human_review);
        assert_eq!(
            receipt.reason_code,
            "ambiguous_contradiction_requires_review"
        );
    }

    /// F5 fix: ambiguity is derived by the arbitrator, not volunteered by the
    /// writer. An equal-authority conflict from a different source pipeline
    /// quarantines even when the incoming request carries no tag at all.
    #[test]
    fn equal_authority_cross_source_contradiction_quarantines_without_caller_tag() {
        let receipt = evaluate_admission(
            &AdmissionPolicy::default(),
            &request(),
            &[existing(
                "tenant-a",
                "memory-rival",
                "sha256:other-content",
                90,
                ConflictEvidence::None,
            )],
        );

        assert_eq!(receipt.action, AdmissionAction::Quarantine);
        assert!(receipt.requires_human_review);
        assert_eq!(
            receipt.reason_code,
            "equal_authority_contradiction_requires_review"
        );
        assert_eq!(
            receipt.target_memory_ids,
            vec![MemoryId::new("memory-rival")]
        );
    }

    /// The ordinary supersession flow — the same pipeline updating its own
    /// fact at the same authority tier — must not be caught by the derived
    /// ambiguity gate.
    #[test]
    fn equal_authority_same_source_update_still_supersedes() {
        let mut own_prior = existing(
            "tenant-a",
            "memory-own",
            "sha256:other-content",
            90,
            ConflictEvidence::None,
        );
        own_prior.source_hash = SourceHash::new("sha256:source-a");

        let receipt = evaluate_admission(&AdmissionPolicy::default(), &request(), &[own_prior]);

        assert_eq!(receipt.action, AdmissionAction::Supersede);
        assert_eq!(receipt.target_memory_ids, vec![MemoryId::new("memory-own")]);
    }

    #[test]
    fn missing_provenance_is_rejected_with_stable_reasons() {
        let mut req = request();
        req.content_hash = None;
        req.provenance.source_hash = None;
        req.provenance.writer_id = None;

        let receipt = evaluate_admission(&AdmissionPolicy::default(), &req, &[]);

        assert_eq!(receipt.action, AdmissionAction::Reject);
        assert_eq!(
            receipt.reason_code,
            "missing_provenance:content_hash,source_hash,writer_id"
        );
    }

    #[test]
    fn foreign_tenant_candidates_cannot_merge_or_conflict() {
        let receipt = evaluate_admission(
            &AdmissionPolicy::default(),
            &request(),
            &[existing(
                "tenant-b",
                "foreign-memory",
                "sha256:new-content",
                100,
                ConflictEvidence::AmbiguousContradiction,
            )],
        );

        assert_eq!(receipt.action, AdmissionAction::Admit);
        assert_eq!(receipt.ignored_foreign_candidates, 1);
        assert!(receipt.evaluated_candidate_ids.is_empty());
        assert!(receipt.target_memory_ids.is_empty());
    }

    #[test]
    fn consolidation_receipt_preserves_sorted_deduplicated_lineage() {
        let mut req = request();
        req.consolidation = Some(ConsolidationInput {
            method: "  Rolling Summary V1 ".into(),
            expected_parent_count: 2,
            parents: vec![
                ConsolidationParent::new("tenant-a", "memory-b", "sha256:b"),
                ConsolidationParent::new("tenant-a", "memory-a", "sha256:a"),
                ConsolidationParent::new("tenant-a", "memory-a", "sha256:a"),
            ],
        });

        let receipt = evaluate_admission(&AdmissionPolicy::default(), &req, &[]);

        assert_eq!(receipt.action, AdmissionAction::Admit);
        assert_eq!(receipt.reason_code, "consolidation_with_verified_lineage");
        let lineage = receipt.consolidation_lineage.unwrap();
        assert_eq!(lineage.method, "rolling summary v1");
        assert_eq!(
            lineage
                .parents
                .iter()
                .map(|parent| parent.memory_id.0.as_str())
                .collect::<Vec<_>>(),
            vec!["memory-a", "memory-b"]
        );
    }

    #[test]
    fn consolidation_parent_budget_fails_closed() {
        let mut req = request();
        req.consolidation = Some(ConsolidationInput {
            method: "rolling-summary-v1".into(),
            expected_parent_count: MAX_CONSOLIDATION_PARENTS + 1,
            parents: Vec::new(),
        });

        let receipt = evaluate_admission(&AdmissionPolicy::default(), &req, &[]);

        assert_eq!(receipt.action, AdmissionAction::Reject);
        assert_eq!(receipt.reason_code, "invalid_consolidation_parent_count");
    }
}
