use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// Result of Gate selection.
#[derive(Clone, Debug)]
pub struct SelectionOutcome {
    pub winner_branch_id: Uuid,
    pub archived_branch_ids: Vec<Uuid>,
}

pub(super) async fn ensure_parent_company(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    parent_run_id: Uuid,
) -> Result<(), String> {
    let parent_company: Option<Uuid> = sqlx::query_scalar(
        "SELECT company_id FROM agent_runs_stored
              WHERE id = $1
              FOR UPDATE",
    )
    .bind(parent_run_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("parent run lookup failed: {error}"))?;
    match parent_company {
        None => Err("parent run does not exist".to_owned()),
        Some(owner) if owner != company_id => {
            Err("parent run belongs to a different company".to_owned())
        }
        Some(_) => Ok(()),
    }
}

/// Authenticated Gate selection for consequential Flywheel choice policies.
///
/// This path refuses selection until every branch binds a definitively settled
/// tenant-local child run and a broker-proven common parent workspace. The
/// database commits the selection, immutable principal, evidence digest, and
/// exact system receipt atomically.
pub async fn select_winner_authenticated(
    pool: &PgPool,
    company_id: Uuid,
    fork_id: Uuid,
    winner_branch_id: Uuid,
    principal_token: &str,
    rationale: &str,
) -> Result<SelectionOutcome, String> {
    let rationale = rationale.trim();
    if rationale.is_empty() {
        return Err("gate selection requires a non-empty rationale".to_owned());
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("authenticated Gate tenant transaction failed: {error}"))?;
    let selected: (Uuid, Vec<Uuid>) = sqlx::query_as(
        "SELECT selected_winner_branch_id,archived_branch_ids
           FROM company_select_flywheel_choice_run_fork_winner_with_spend($1,$2,$3,$4,$5)",
    )
    .bind(company_id)
    .bind(principal_token)
    .bind(fork_id)
    .bind(winner_branch_id)
    .bind(rationale)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("authenticated gate selection refused: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("authenticated Gate tenant transaction commit failed: {error}"))?;
    Ok(SelectionOutcome {
        winner_branch_id: selected.0,
        archived_branch_ids: selected.1,
    })
}

/// Transaction-bound form used by authenticated HTTP/API adapters.
///
/// The database function owns the consequential Gate transition: it verifies
/// the sealed owner/admin principal, recomputes settled branch evidence and
/// spend, archives every loser, and appends the immutable Gate receipt.  The
/// adapter supplies the already-admitted transaction so the Company OS
/// authority lock and principal revalidation remain in the same transaction
/// boundary; no adapter-side winner mutation is allowed.
pub async fn select_winner_authenticated_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    principal_token: &str,
    fork_id: Uuid,
    winner_branch_id: Uuid,
    rationale: &str,
) -> Result<SelectionOutcome, sqlx::Error> {
    let selected: (Uuid, Vec<Uuid>) = sqlx::query_as(
        "SELECT selected_winner_branch_id,archived_branch_ids
           FROM company_select_flywheel_choice_run_fork_winner_with_spend($1,$2,$3,$4,$5)",
    )
    .bind(company_id)
    .bind(principal_token)
    .bind(fork_id)
    .bind(winner_branch_id)
    .bind(rationale)
    .fetch_one(&mut **tx)
    .await?;
    Ok(SelectionOutcome {
        winner_branch_id: selected.0,
        archived_branch_ids: selected.1,
    })
}
