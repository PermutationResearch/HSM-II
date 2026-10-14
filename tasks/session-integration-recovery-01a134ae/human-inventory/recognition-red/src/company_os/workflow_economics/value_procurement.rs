//! Customer-value and procurement evidence interpretation without model scoring.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommercialEvidenceKind {
    PaidPilotAccepted,
    ContractSigned,
    Renewal,
    Expansion,
    ExplicitRejection,
    InternalValueEstimate,
    LlmScore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommercialEvidenceSource {
    PaymentReceipt,
    SignedContract,
    CrmStage,
    CustomerRejection,
    RenewalRecord,
    ExpansionRecord,
    PaidPilotContract,
    InternalEstimate,
    LlmClaim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommercialEvidenceConfidence {
    Verified,
    High,
    Medium,
    Low,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommercialEvidenceEvent {
    pub id: Uuid,
    pub kind: CommercialEvidenceKind,
    pub source_authority: CommercialEvidenceSource,
    pub confidence: CommercialEvidenceConfidence,
    pub occurred_at: DateTime<Utc>,
    pub evidence_ref: String,
    pub supersedes_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WillingnessToPayStatus {
    Confirmed,
    Rejected,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WillingnessToPayAssessment {
    pub status: WillingnessToPayStatus,
    pub latest_qualifying_event_id: Option<Uuid>,
    pub qualifying_event_ids: Vec<Uuid>,
    pub excluded_event_ids: Vec<Uuid>,
}

pub fn assess_willingness_to_pay(events: &[CommercialEvidenceEvent]) -> WillingnessToPayAssessment {
    let superseded: BTreeSet<_> = events
        .iter()
        .filter_map(|event| event.supersedes_id)
        .collect();
    let mut active: Vec<_> = events
        .iter()
        .filter(|event| !superseded.contains(&event.id))
        .collect();
    active.sort_by_key(|event| (event.occurred_at, event.id));
    let mut qualifying_event_ids = Vec::new();
    let mut excluded_event_ids = Vec::new();
    let mut status = WillingnessToPayStatus::Unknown;
    let mut latest_qualifying_event_id = None;
    for event in active {
        if event.evidence_ref.trim().is_empty()
            || !matches!(
                event.confidence,
                CommercialEvidenceConfidence::Verified | CommercialEvidenceConfidence::High
            )
            || !source_qualifies(event.kind, event.source_authority)
        {
            excluded_event_ids.push(event.id);
            continue;
        }
        match event.kind {
            CommercialEvidenceKind::PaidPilotAccepted
            | CommercialEvidenceKind::ContractSigned
            | CommercialEvidenceKind::Renewal
            | CommercialEvidenceKind::Expansion => {
                status = WillingnessToPayStatus::Confirmed;
                latest_qualifying_event_id = Some(event.id);
                qualifying_event_ids.push(event.id);
            }
            CommercialEvidenceKind::ExplicitRejection => {
                status = WillingnessToPayStatus::Rejected;
                latest_qualifying_event_id = Some(event.id);
                qualifying_event_ids.push(event.id);
            }
            CommercialEvidenceKind::InternalValueEstimate | CommercialEvidenceKind::LlmScore => {
                excluded_event_ids.push(event.id);
            }
        }
    }
    WillingnessToPayAssessment {
        status,
        latest_qualifying_event_id,
        qualifying_event_ids,
        excluded_event_ids,
    }
}

fn source_qualifies(kind: CommercialEvidenceKind, source: CommercialEvidenceSource) -> bool {
    match kind {
        CommercialEvidenceKind::PaidPilotAccepted => matches!(
            source,
            CommercialEvidenceSource::PaidPilotContract | CommercialEvidenceSource::PaymentReceipt
        ),
        CommercialEvidenceKind::ContractSigned => matches!(
            source,
            CommercialEvidenceSource::SignedContract | CommercialEvidenceSource::CrmStage
        ),
        CommercialEvidenceKind::Renewal => matches!(
            source,
            CommercialEvidenceSource::RenewalRecord | CommercialEvidenceSource::CrmStage
        ),
        CommercialEvidenceKind::Expansion => matches!(
            source,
            CommercialEvidenceSource::ExpansionRecord | CommercialEvidenceSource::CrmStage
        ),
        CommercialEvidenceKind::ExplicitRejection => matches!(
            source,
            CommercialEvidenceSource::CustomerRejection | CommercialEvidenceSource::CrmStage
        ),
        CommercialEvidenceKind::InternalValueEstimate | CommercialEvidenceKind::LlmScore => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcurementStage {
    Discovery,
    Security,
    Legal,
    ItIntegration,
    Pilot,
    CommercialApproval,
    Signed,
    Rejected,
    Renewal,
    Expansion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcurementEvent {
    pub id: Uuid,
    pub stage: ProcurementStage,
    pub occurred_at: DateTime<Utc>,
    pub supersedes_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcurementTimeline {
    pub active_event_ids: Vec<Uuid>,
    pub superseded_event_ids: Vec<Uuid>,
    pub explicit_gaps: Vec<ProcurementStage>,
    pub elapsed_seconds: Option<u64>,
    pub ordering_valid: bool,
}

pub fn summarize_procurement(events: &[ProcurementEvent]) -> ProcurementTimeline {
    let superseded: BTreeSet<_> = events
        .iter()
        .filter_map(|event| event.supersedes_id)
        .collect();
    let mut active: Vec<_> = events
        .iter()
        .filter(|event| !superseded.contains(&event.id))
        .collect();
    active.sort_by_key(|event| (event.occurred_at, event.id));
    // Signed and Rejected are mutually exclusive terminal outcomes of the same
    // CommercialApproval branch point and share a stage_rank, so the pairwise
    // rank check below cannot see a contradiction between them regardless of
    // which one comes first; treat their coexistence as an ordering violation
    // outright.
    let has_contradictory_terminal_outcomes = active
        .iter()
        .any(|event| event.stage == ProcurementStage::Signed)
        && active
            .iter()
            .any(|event| event.stage == ProcurementStage::Rejected);
    let ordering_valid = !has_contradictory_terminal_outcomes
        && active
            .windows(2)
            .all(|pair| stage_rank(pair[0].stage) <= stage_rank(pair[1].stage));
    let elapsed_seconds = if ordering_valid && active.len() >= 2 {
        Some(
            (active.last().unwrap().occurred_at - active.first().unwrap().occurred_at)
                .num_seconds()
                .max(0) as u64,
        )
    } else {
        None
    };
    let present: BTreeSet<_> = active.iter().map(|event| event.stage).collect();
    let explicit_gaps = match (active.first(), active.last()) {
        (Some(first), Some(last)) if ordering_valid => canonical_path()
            .into_iter()
            .filter(|stage| {
                stage_rank(*stage) > stage_rank(first.stage)
                    && stage_rank(*stage) < stage_rank(last.stage)
                    && !present.contains(stage)
            })
            .collect(),
        _ => Vec::new(),
    };
    ProcurementTimeline {
        active_event_ids: active.iter().map(|event| event.id).collect(),
        superseded_event_ids: superseded.into_iter().collect(),
        explicit_gaps,
        elapsed_seconds,
        ordering_valid,
    }
}

fn stage_rank(stage: ProcurementStage) -> u8 {
    match stage {
        ProcurementStage::Discovery => 0,
        ProcurementStage::Security => 1,
        ProcurementStage::Legal => 2,
        ProcurementStage::ItIntegration => 3,
        ProcurementStage::Pilot => 4,
        ProcurementStage::CommercialApproval => 5,
        ProcurementStage::Signed | ProcurementStage::Rejected => 6,
        ProcurementStage::Renewal => 7,
        ProcurementStage::Expansion => 8,
    }
}

fn canonical_path() -> [ProcurementStage; 9] {
    [
        ProcurementStage::Discovery,
        ProcurementStage::Security,
        ProcurementStage::Legal,
        ProcurementStage::ItIntegration,
        ProcurementStage::Pilot,
        ProcurementStage::CommercialApproval,
        ProcurementStage::Signed,
        ProcurementStage::Renewal,
        ProcurementStage::Expansion,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use uuid::Uuid;

    fn at(day: u32) -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 7, day, 0, 0, 0).unwrap()
    }

    fn event(day: u32, kind: CommercialEvidenceKind) -> CommercialEvidenceEvent {
        let source_authority = match kind {
            CommercialEvidenceKind::PaidPilotAccepted => {
                CommercialEvidenceSource::PaidPilotContract
            }
            CommercialEvidenceKind::ContractSigned => CommercialEvidenceSource::SignedContract,
            CommercialEvidenceKind::Renewal => CommercialEvidenceSource::RenewalRecord,
            CommercialEvidenceKind::Expansion => CommercialEvidenceSource::ExpansionRecord,
            CommercialEvidenceKind::ExplicitRejection => {
                CommercialEvidenceSource::CustomerRejection
            }
            CommercialEvidenceKind::InternalValueEstimate => {
                CommercialEvidenceSource::InternalEstimate
            }
            CommercialEvidenceKind::LlmScore => CommercialEvidenceSource::LlmClaim,
        };
        CommercialEvidenceEvent {
            id: Uuid::new_v4(),
            kind,
            source_authority,
            confidence: CommercialEvidenceConfidence::Verified,
            occurred_at: at(day),
            evidence_ref: format!("contract:{day}"),
            supersedes_id: None,
        }
    }

    #[test]
    fn internal_estimates_and_llm_scores_never_establish_willingness_to_pay() {
        let assessment = assess_willingness_to_pay(&[
            event(1, CommercialEvidenceKind::InternalValueEstimate),
            event(2, CommercialEvidenceKind::LlmScore),
        ]);
        assert_eq!(assessment.status, WillingnessToPayStatus::Unknown);
        assert!(assessment.qualifying_event_ids.is_empty());
        assert_eq!(assessment.excluded_event_ids.len(), 2);
    }

    #[test]
    fn paid_and_signed_evidence_confirm_willingness_to_pay() {
        let pilot = event(1, CommercialEvidenceKind::PaidPilotAccepted);
        let signed = event(2, CommercialEvidenceKind::ContractSigned);
        let assessment = assess_willingness_to_pay(&[pilot.clone(), signed.clone()]);
        assert_eq!(assessment.status, WillingnessToPayStatus::Confirmed);
        assert_eq!(assessment.latest_qualifying_event_id, Some(signed.id));
        assert_eq!(assessment.qualifying_event_ids, vec![pilot.id, signed.id]);
    }

    #[test]
    fn later_explicit_rejection_is_preserved_as_rejected_evidence() {
        let signed = event(1, CommercialEvidenceKind::ContractSigned);
        let rejected = event(2, CommercialEvidenceKind::ExplicitRejection);
        let assessment = assess_willingness_to_pay(&[signed, rejected.clone()]);
        assert_eq!(assessment.status, WillingnessToPayStatus::Rejected);
        assert_eq!(assessment.latest_qualifying_event_id, Some(rejected.id));
    }

    #[test]
    fn qualifying_kind_without_an_evidence_reference_is_refused() {
        let mut unsupported = event(1, CommercialEvidenceKind::ContractSigned);
        unsupported.evidence_ref.clear();
        let assessment = assess_willingness_to_pay(&[unsupported.clone()]);
        assert_eq!(assessment.status, WillingnessToPayStatus::Unknown);
        assert_eq!(assessment.excluded_event_ids, vec![unsupported.id]);
    }

    #[test]
    fn llm_claim_with_a_reference_cannot_impersonate_a_signed_contract() {
        let mut unsupported = event(1, CommercialEvidenceKind::ContractSigned);
        unsupported.source_authority = CommercialEvidenceSource::LlmClaim;
        let assessment = assess_willingness_to_pay(&[unsupported.clone()]);
        assert_eq!(assessment.status, WillingnessToPayStatus::Unknown);
        assert_eq!(assessment.excluded_event_ids, vec![unsupported.id]);
    }

    #[test]
    fn low_confidence_commercial_claim_does_not_establish_willingness_to_pay() {
        let mut unsupported = event(1, CommercialEvidenceKind::ContractSigned);
        unsupported.confidence = CommercialEvidenceConfidence::Low;
        let assessment = assess_willingness_to_pay(&[unsupported.clone()]);
        assert_eq!(assessment.status, WillingnessToPayStatus::Unknown);
        assert_eq!(assessment.excluded_event_ids, vec![unsupported.id]);
    }

    #[test]
    fn procurement_timeline_reports_skipped_stages_and_exact_duration() {
        let timeline = summarize_procurement(&[
            ProcurementEvent {
                id: Uuid::new_v4(),
                stage: ProcurementStage::Discovery,
                occurred_at: at(1),
                supersedes_id: None,
            },
            ProcurementEvent {
                id: Uuid::new_v4(),
                stage: ProcurementStage::Legal,
                occurred_at: at(3),
                supersedes_id: None,
            },
            ProcurementEvent {
                id: Uuid::new_v4(),
                stage: ProcurementStage::Signed,
                occurred_at: at(11),
                supersedes_id: None,
            },
        ]);
        assert!(timeline.ordering_valid);
        assert_eq!(timeline.elapsed_seconds, Some(10 * 86_400));
        assert_eq!(
            timeline.explicit_gaps,
            vec![
                ProcurementStage::Security,
                ProcurementStage::ItIntegration,
                ProcurementStage::Pilot,
                ProcurementStage::CommercialApproval,
            ]
        );
    }

    #[test]
    fn append_only_correction_replaces_prior_stage_without_hiding_lineage() {
        let original = ProcurementEvent {
            id: Uuid::new_v4(),
            stage: ProcurementStage::Security,
            occurred_at: at(2),
            supersedes_id: None,
        };
        let correction = ProcurementEvent {
            id: Uuid::new_v4(),
            stage: ProcurementStage::Legal,
            occurred_at: at(2),
            supersedes_id: Some(original.id),
        };
        let timeline = summarize_procurement(&[original.clone(), correction.clone()]);
        assert_eq!(timeline.active_event_ids, vec![correction.id]);
        assert_eq!(timeline.superseded_event_ids, vec![original.id]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn postgres_commercial_ledgers_enforce_tenancy_idempotency_and_evidence_authority(
        pool: sqlx::PgPool,
    ) {
        async fn company(pool: &sqlx::PgPool, label: &str) -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
            )
            .bind(format!("commercial-{label}-{}", Uuid::new_v4()))
            .bind(format!("Commercial {label}"))
            .fetch_one(pool)
            .await
            .unwrap()
        }
        async fn workflow_customer(
            pool: &sqlx::PgPool,
            company_id: Uuid,
            key: &str,
        ) -> (Uuid, Uuid) {
            let workflow_id = sqlx::query_scalar(
                "INSERT INTO company_workflow_states(company_id,workflow_key,title) VALUES($1,$2,'Commercial') RETURNING id",
            )
            .bind(company_id)
            .bind(key)
            .fetch_one(pool)
            .await
            .unwrap();
            let customer_id = sqlx::query_scalar(
                "INSERT INTO company_customers(company_id,name,status) VALUES($1,$2,'prospect') RETURNING id",
            )
            .bind(company_id)
            .bind(format!("Customer {key}"))
            .fetch_one(pool)
            .await
            .unwrap();
            (workflow_id, customer_id)
        }

        let company_a = company(&pool, "a").await;
        let company_b = company(&pool, "b").await;
        let (workflow_a, customer_a) = workflow_customer(&pool, company_a, "sales").await;
        let (workflow_b, customer_b) = workflow_customer(&pool, company_b, "sales").await;
        let occurred_at = Utc::now() - chrono::Duration::days(1);
        let value_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_workflow_value_events(
                   company_id,workflow_id,workflow_version,customer_id,value_type,
                   evidence_status,amount,unit,currency,provenance,confidence,
                   source_type,source_id,evidence_ref,idempotency_key,occurred_at)
               VALUES($1,$2,'v1',$3,'revenue','realized',100,'money','USD',
                      'observed','verified','invoice','invoice-1','invoice:1',
                      'value-import-1',$4) RETURNING id"#,
        )
        .bind(company_a)
        .bind(workflow_a)
        .bind(customer_a)
        .bind(occurred_at)
        .fetch_one(&pool)
        .await
        .unwrap();
        let paid_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_workflow_procurement_events(
                   company_id,workflow_id,workflow_version,customer_id,sequence,stage,
                   commercial_evidence,amount,currency,source_type,source_id,evidence_ref,
                   confidence,idempotency_key,occurred_at)
               VALUES($1,$2,'v1',$3,1,'pilot','paid_pilot_accepted',250,'USD',
                      'paid_pilot_contract','pilot-1','contract:pilot-1','verified',
                      'procurement-import-1',$4) RETURNING id"#,
        )
        .bind(company_a)
        .bind(workflow_a)
        .bind(customer_a)
        .bind(occurred_at)
        .fetch_one(&pool)
        .await
        .unwrap();

        let duplicate = sqlx::query(
            r#"INSERT INTO company_workflow_procurement_events(
                   company_id,workflow_id,workflow_version,customer_id,sequence,stage,
                   source_type,source_id,evidence_ref,confidence,idempotency_key,occurred_at)
               VALUES($1,$2,'v1',$3,2,'legal','crm_stage','legal-1','crm:legal',
                      'high','procurement-import-1',$4)"#,
        )
        .bind(company_a)
        .bind(workflow_a)
        .bind(customer_a)
        .bind(occurred_at)
        .execute(&pool)
        .await;
        assert!(duplicate.is_err());

        let llm_claim = sqlx::query(
            r#"INSERT INTO company_workflow_procurement_events(
                   company_id,workflow_id,workflow_version,customer_id,sequence,stage,
                   commercial_evidence,amount,currency,source_type,source_id,evidence_ref,
                   confidence,idempotency_key,occurred_at)
               VALUES($1,$2,'v1',$3,2,'signed','contract_signed',500,'USD',
                      'llm_score','claim-1','chat:claim','verified','llm-claim',$4)"#,
        )
        .bind(company_a)
        .bind(workflow_a)
        .bind(customer_a)
        .bind(occurred_at)
        .execute(&pool)
        .await;
        assert!(llm_claim.is_err());

        let cross_tenant = sqlx::query(
            r#"INSERT INTO company_workflow_procurement_events(
                   company_id,workflow_id,workflow_version,customer_id,sequence,stage,
                   source_type,source_id,evidence_ref,confidence,idempotency_key,occurred_at)
               VALUES($1,$2,'v1',$3,1,'discovery','crm_stage','cross','crm:cross',
                      'high','cross',$4)"#,
        )
        .bind(company_b)
        .bind(workflow_a)
        .bind(customer_a)
        .bind(occurred_at)
        .execute(&pool)
        .await;
        assert!(cross_tenant.is_err());

        let mutation =
            sqlx::query("UPDATE company_workflow_value_events SET amount=999 WHERE id=$1")
                .bind(value_id)
                .execute(&pool)
                .await;
        assert!(mutation.is_err());

        let mut runtime = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_runtime")
            .execute(&mut *runtime)
            .await
            .unwrap();
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_a)
            .execute(&mut *runtime)
            .await
            .unwrap();
        let visible_a: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_workflow_procurement_events WHERE company_id=$1",
        )
        .bind(company_a)
        .fetch_one(&mut *runtime)
        .await
        .unwrap();
        let visible_b: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_workflow_procurement_events WHERE company_id=$1",
        )
        .bind(company_b)
        .fetch_one(&mut *runtime)
        .await
        .unwrap();
        assert_eq!(visible_a, 1);
        assert_eq!(visible_b, 0);
        runtime.rollback().await.unwrap();

        let assessment = assess_willingness_to_pay(&[CommercialEvidenceEvent {
            id: paid_id,
            kind: CommercialEvidenceKind::PaidPilotAccepted,
            source_authority: CommercialEvidenceSource::PaidPilotContract,
            confidence: CommercialEvidenceConfidence::Verified,
            occurred_at,
            evidence_ref: "contract:pilot-1".into(),
            supersedes_id: None,
        }]);
        assert_eq!(assessment.status, WillingnessToPayStatus::Confirmed);

        // Prove the other tenant's valid identities are independent, not absent.
        assert_ne!(workflow_a, workflow_b);
        assert_ne!(customer_a, customer_b);
    }
}
