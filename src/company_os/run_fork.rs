//! Run fork ledger (bead `hsm-run-fork-branching-exw`, first slice).
//!
//! Forks a run at a decision point into competing branches and lets the
//! Gate/council machinery pick a winner. This module owns the durable
//! lineage and settlement invariants:
//!
//! - every branch gets its own workspace slug and budget scope, unique
//!   within the fork (the write-isolation and spend-attribution ground);
//! - gate selection is atomic and at-most-once: the winner is marked `won`,
//!   every other branch is ARCHIVED — never deleted — and the selection
//!   rationale is committed with a system-origin governance receipt in the
//!   same transaction;
//! - a second selection attempt fails closed.
//!
//! Branch EXECUTION composes above this ledger: worktree/CoW provisioning
//! (`cow_workspace`), spawning the child runs through the shared runtime
//! API, and assembling the evidence packs the Gate consumes. Nothing here
//! runs a branch; the ledger only makes forking auditable and settlement
//! exact.

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::vcs_broker::{
    provision_governed_workspace_clone, VcsBrokerCloneReceipt, VcsBrokerCloneRequest,
    VcsBrokerVault,
};

mod flywheel_gate;
pub use flywheel_gate::{select_winner_authenticated, SelectionOutcome};

/// One branch to create at fork time.
#[derive(Clone, Debug)]
pub struct ForkBranchSpec {
    pub label: String,
    pub workspace_slug: String,
    pub budget_scope: String,
}

/// A created fork with its branch ids, in the order given.
#[derive(Clone, Debug)]
pub struct ForkOutcome {
    pub fork_id: Uuid,
    pub branch_ids: Vec<Uuid>,
}

/// Creates a fork of `parent_run_id` at `fork_point_sequence` with at least
/// two branches, atomically with its authoring receipt.
///
/// # Errors
///
/// Fewer than two branches, duplicate labels/workspaces/budget scopes,
/// an unknown parent run, or database failures.
pub async fn fork_run(
    pool: &PgPool,
    company_id: Uuid,
    parent_run_id: Uuid,
    fork_point_sequence: i64,
    created_by: &str,
    branches: &[ForkBranchSpec],
) -> Result<ForkOutcome, String> {
    if branches.len() < 2 {
        return Err("a fork requires at least two branches".to_owned());
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("fork transaction failed: {error}"))?;
    flywheel_gate::ensure_parent_company(&mut tx, company_id, parent_run_id).await?;
    let fork_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO company_os_run_forks
             (company_id, parent_run_id, fork_point_sequence, created_by)
         VALUES ($1, $2, $3, $4)
         RETURNING id",
    )
    .bind(company_id)
    .bind(parent_run_id)
    .bind(fork_point_sequence)
    .bind(created_by)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("fork creation refused: {error}"))?;

    let mut branch_ids = Vec::with_capacity(branches.len());
    for branch in branches {
        let branch_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_os_run_fork_branches
                 (company_id, fork_id, label, workspace_slug, budget_scope)
             VALUES ($1, $2, $3, $4, $5)
             RETURNING id",
        )
        .bind(company_id)
        .bind(fork_id)
        .bind(&branch.label)
        .bind(&branch.workspace_slug)
        .bind(&branch.budget_scope)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| format!("fork branch `{}` refused: {error}", branch.label))?;
        branch_ids.push(branch_id);
    }

    sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1, $2, 'run_fork_created', 'run_fork', $3, $4, 'info', 'system')",
    )
    .bind(company_id)
    .bind(created_by)
    .bind(fork_id.to_string())
    .bind(sqlx::types::Json(json!({
        "schema": "company_os.run_fork.v1",
        "parent_run_id": parent_run_id,
        "fork_point_sequence": fork_point_sequence,
        "branches": branches.iter().map(|branch| json!({
            "label": branch.label,
            "workspace_slug": branch.workspace_slug,
            "budget_scope": branch.budget_scope,
        })).collect::<Vec<_>>(),
    })))
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("fork receipt failed: {error}"))?;

    tx.commit()
        .await
        .map_err(|error| format!("fork commit failed: {error}"))?;
    Ok(ForkOutcome {
        fork_id,
        branch_ids,
    })
}

/// Gate selection: marks `winner_branch_id` as `won`, archives every other
/// branch, and commits the rationale plus a system-origin receipt in one
/// transaction. At-most-once: a fork that already selected fails closed.
///
/// # Errors
///
/// An already-selected fork, a winner that does not belong to the fork, an
/// empty rationale, or database failures.
pub async fn select_winner(
    pool: &PgPool,
    company_id: Uuid,
    fork_id: Uuid,
    winner_branch_id: Uuid,
    selected_by: &str,
    rationale: &str,
) -> Result<SelectionOutcome, String> {
    let rationale = rationale.trim();
    if rationale.is_empty() {
        return Err("gate selection requires a non-empty rationale".to_owned());
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("selection transaction failed: {error}"))?;
    // Serialize on the fork row and enforce at-most-once selection.
    let existing_winner: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT winner_branch_id FROM company_os_run_forks
          WHERE company_id = $1 AND id = $2
          FOR UPDATE",
    )
    .bind(company_id)
    .bind(fork_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("fork lookup failed: {error}"))?;
    match existing_winner {
        None => return Err("unknown fork for this company".to_owned()),
        Some(Some(_)) => {
            return Err(
                "this fork already selected a winner; selection is at-most-once".to_owned(),
            );
        }
        Some(None) => {}
    }
    let winner_rows = sqlx::query(
        "UPDATE company_os_run_fork_branches
            SET state = 'won', settled_at = now()
          WHERE company_id = $1 AND fork_id = $2 AND id = $3 AND state = 'executing'",
    )
    .bind(company_id)
    .bind(fork_id)
    .bind(winner_branch_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("winner settlement failed: {error}"))?
    .rows_affected();
    if winner_rows != 1 {
        return Err("the winner must be one of this fork's executing branches".to_owned());
    }
    let archived: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE company_os_run_fork_branches
            SET state = 'archived', settled_at = now()
          WHERE company_id = $1 AND fork_id = $2 AND id <> $3 AND state = 'executing'
          RETURNING id",
    )
    .bind(company_id)
    .bind(fork_id)
    .bind(winner_branch_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| format!("loser archival failed: {error}"))?;
    sqlx::query(
        "UPDATE company_os_run_forks
            SET winner_branch_id = $3, selection_rationale = $4, selected_at = now()
          WHERE company_id = $1 AND id = $2",
    )
    .bind(company_id)
    .bind(fork_id)
    .bind(winner_branch_id)
    .bind(rationale)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("selection record failed: {error}"))?;
    sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1, $2, 'run_fork_selected', 'run_fork', $3, $4, 'info', 'system')",
    )
    .bind(company_id)
    .bind(selected_by)
    .bind(fork_id.to_string())
    .bind(sqlx::types::Json(json!({
        "schema": "company_os.run_fork_selection.v1",
        "winner_branch_id": winner_branch_id,
        "archived_branch_ids": archived,
        "rationale": rationale,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("selection receipt failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("selection commit failed: {error}"))?;
    Ok(SelectionOutcome {
        winner_branch_id,
        archived_branch_ids: archived,
    })
}

/// A spawned child run bound to a branch (`bound` is false on an idempotent
/// re-bind of the same run).
#[derive(Clone, Debug)]
pub struct BranchRunBinding {
    pub bound: bool,
}

/// Binds the child run executing a branch to that branch — the run-spawning
/// composition point above the fork ledger. A branch binds at most one run:
/// re-binding the same run is an idempotent no-op, a different run is refused.
/// Only an `executing` branch (i.e. before gate selection settles it) can bind,
/// and the run must belong to the same company. Authored with a system-origin
/// receipt in the same transaction.
///
/// # Errors
///
/// An unknown branch, a branch that is not executing, a branch already bound to
/// a different run, an unknown or cross-tenant run, or database failures.
pub async fn bind_branch_run(
    pool: &PgPool,
    company_id: Uuid,
    branch_id: Uuid,
    branch_run_id: Uuid,
    bound_by: &str,
) -> Result<BranchRunBinding, String> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("branch run binding transaction failed: {error}"))?;
    // Serialize on the branch row.
    let branch: Option<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT state, branch_run_id FROM company_os_run_fork_branches
          WHERE company_id = $1 AND id = $2
          FOR UPDATE",
    )
    .bind(company_id)
    .bind(branch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("branch lookup failed: {error}"))?;
    let (state, existing_run) = match branch {
        None => return Err("unknown fork branch for this company".to_owned()),
        Some(branch) => branch,
    };
    if let Some(existing) = existing_run {
        // Re-binding the same run is idempotent; a different run is refused.
        if existing == branch_run_id {
            return Ok(BranchRunBinding { bound: false });
        }
        return Err("fork branch is already bound to a different run".to_owned());
    }
    if state != "executing" {
        return Err("only an executing branch can bind a run".to_owned());
    }
    // The bound run must belong to this company.
    let run_company: Option<Uuid> =
        sqlx::query_scalar("SELECT company_id FROM agent_runs WHERE id = $1")
            .bind(branch_run_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| format!("branch run lookup failed: {error}"))?;
    match run_company {
        None => return Err("branch run does not exist".to_owned()),
        Some(owner) if owner != company_id => {
            return Err("branch run belongs to a different company".to_owned());
        }
        Some(_) => {}
    }
    let bound_rows = sqlx::query(
        "UPDATE company_os_run_fork_branches
            SET branch_run_id = $3
          WHERE company_id = $1 AND id = $2
            AND state = 'executing' AND branch_run_id IS NULL",
    )
    .bind(company_id)
    .bind(branch_id)
    .bind(branch_run_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("branch run binding failed: {error}"))?
    .rows_affected();
    if bound_rows != 1 {
        return Err("fork branch run binding raced with another writer".to_owned());
    }
    sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1, $2, 'run_fork_branch_run_bound', 'run_fork_branch', $3, $4, 'info', 'system')",
    )
    .bind(company_id)
    .bind(bound_by)
    .bind(branch_id.to_string())
    .bind(sqlx::types::Json(json!({
        "schema": "company_os.run_fork_branch_run.v1",
        "branch_id": branch_id,
        "branch_run_id": branch_run_id,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("branch run binding receipt failed: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("branch run binding commit failed: {error}"))?;
    Ok(BranchRunBinding { bound: true })
}

/// Provisions a fork branch's isolated workspace as a governed copy-on-write
/// clone of the parent run's published workspace — the bridge that turns the
/// fork ledger's declared "isolation ground" into a real, ledgered, write-
/// isolated broker workspace.
///
/// The binding invariant is `branch.workspace_slug == clone_request.clone_slug`:
/// a branch's declared workspace, when CoW isolation is used, IS the governed
/// clone slug provisioned for it, so the fork ledger and the broker agree on
/// exactly one workspace identity per branch. The clone itself (capability
/// assertion, ledger row, teardown safety) is the y5x governed clone path; this
/// only composes it onto a branch and records the link.
///
/// # Errors
///
/// An unknown branch, a branch that is not executing, a branch whose declared
/// workspace does not match the requested clone, a company mismatch, a failed
/// clone (missing capability, missing parent, digest drift), or database
/// failures.
pub async fn provision_branch_workspace(
    vault: &VcsBrokerVault,
    pool: &PgPool,
    company_id: Uuid,
    branch_id: Uuid,
    clone_request: &VcsBrokerCloneRequest,
) -> Result<VcsBrokerCloneReceipt, String> {
    if clone_request.company_id != company_id {
        return Err("clone request company does not match the branch".to_owned());
    }
    let branch: Option<(String, String)> = sqlx::query_as(
        "SELECT state, workspace_slug FROM company_os_run_fork_branches
          WHERE company_id = $1 AND id = $2",
    )
    .bind(company_id)
    .bind(branch_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| format!("branch lookup failed: {error}"))?;
    let (state, workspace_slug) = branch.ok_or("unknown fork branch for this company")?;
    if state != "executing" {
        return Err("only an executing branch can provision its workspace".to_owned());
    }
    if workspace_slug != clone_request.clone_slug {
        return Err("branch workspace slug does not match the requested clone".to_owned());
    }
    // The governed CoW clone: the branch's write-isolated workspace, ledgered
    // under the clone's own capability and teardown-safe.
    let receipt = provision_governed_workspace_clone(vault, pool, clone_request).await?;
    // Record the branch -> provisioned-clone link.
    sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1, 'system', 'run_fork_branch_workspace_provisioned', 'run_fork_branch', $2, $3, 'info', 'system')",
    )
    .bind(company_id)
    .bind(branch_id.to_string())
    .bind(sqlx::types::Json(json!({
        "schema": "company_os.run_fork_branch_workspace.v1",
        "branch_id": branch_id,
        "clone_workspace_slug": receipt.clone_slug(),
        "clone_backend": receipt.backend().slug(),
        "content_digest": receipt.content_digest(),
    })))
    .execute(pool)
    .await
    .map_err(|error| format!("branch workspace receipt failed: {error}"))?;
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::vcs_backend::{RepositoryIdentity, VcsBackendKind, WorkspaceIdentity};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Fork Co', '/tmp/fork', '{}')
               RETURNING id"#,
        )
        .bind(format!("fork-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    async fn run(pool: &PgPool, company_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO agent_runs (company_id, external_system) VALUES ($1, 'test')
             RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("run")
    }

    fn branches() -> Vec<ForkBranchSpec> {
        vec![
            ForkBranchSpec {
                label: "conservative".into(),
                workspace_slug: "ws-conservative".into(),
                budget_scope: "fork/conservative".into(),
            },
            ForkBranchSpec {
                label: "aggressive".into(),
                workspace_slug: "ws-aggressive".into(),
                budget_scope: "fork/aggressive".into(),
            },
        ]
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_fork_records_lineage_isolation_scopes_and_a_receipt(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let outcome = fork_run(&pool, company_id, parent, 41, "operator-1", &branches())
            .await
            .expect("fork");
        assert_eq!(outcome.branch_ids.len(), 2);

        let receipts: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events
              WHERE company_id = $1 AND action = 'run_fork_created' AND origin = 'system'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 1);

        let scopes: Vec<(String, String)> = sqlx::query_as(
            "SELECT workspace_slug, budget_scope FROM company_os_run_fork_branches
              WHERE fork_id = $1 ORDER BY label",
        )
        .bind(outcome.fork_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(scopes.len(), 2);
        assert_ne!(scopes[0].0, scopes[1].0, "distinct workspaces");
        assert_ne!(scopes[0].1, scopes[1].1, "distinct budget scopes");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn branches_cannot_share_a_workspace_and_forks_need_two_branches(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let mut shared = branches();
        shared[1].workspace_slug = shared[0].workspace_slug.clone();
        let error = fork_run(&pool, company_id, parent, 1, "operator-1", &shared)
            .await
            .expect_err("shared workspace must be refused");
        assert!(error.contains("refused"), "{error}");
        // The refused fork left nothing behind (transactional).
        let forks: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM company_os_run_forks WHERE company_id = $1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(forks, 0);

        assert!(
            fork_run(&pool, company_id, parent, 1, "operator-1", &branches()[..1])
                .await
                .is_err(),
            "one branch is not a fork"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn gate_selection_archives_losers_with_rationale_and_is_at_most_once(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let fork = fork_run(&pool, company_id, parent, 7, "operator-1", &branches())
            .await
            .expect("fork");
        let winner = fork.branch_ids[0];
        let outcome = select_winner(
            &pool,
            company_id,
            fork.fork_id,
            winner,
            "gate",
            "conservative branch passed all checks with lower spend",
        )
        .await
        .expect("selection");
        assert_eq!(outcome.archived_branch_ids, vec![fork.branch_ids[1]]);

        let states: Vec<(Uuid, String)> =
            sqlx::query_as("SELECT id, state FROM company_os_run_fork_branches WHERE fork_id = $1")
                .bind(fork.fork_id)
                .fetch_all(&pool)
                .await
                .unwrap();
        for (id, state) in states {
            if id == winner {
                assert_eq!(state, "won");
            } else {
                assert_eq!(state, "archived", "losers are archived, never deleted");
            }
        }
        let rationale: String = sqlx::query_scalar(
            "SELECT selection_rationale FROM company_os_run_forks WHERE id = $1",
        )
        .bind(fork.fork_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(rationale.contains("lower spend"));

        let error = select_winner(
            &pool,
            company_id,
            fork.fork_id,
            fork.branch_ids[1],
            "gate",
            "second thoughts",
        )
        .await
        .expect_err("selection is at-most-once");
        assert!(error.contains("at-most-once"), "{error}");

        let receipts: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events
              WHERE company_id = $1 AND action = 'run_fork_selected'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 1, "exactly one selection receipt");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_foreign_branch_cannot_win_and_empty_rationale_is_refused(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let fork_a = fork_run(&pool, company_id, parent, 1, "operator-1", &branches())
            .await
            .expect("fork a");
        let mut other = branches();
        other[0].workspace_slug = "ws-other-1".into();
        other[1].workspace_slug = "ws-other-2".into();
        other[0].budget_scope = "fork/other-1".into();
        other[1].budget_scope = "fork/other-2".into();
        let fork_b = fork_run(&pool, company_id, parent, 2, "operator-1", &other)
            .await
            .expect("fork b");

        let error = select_winner(
            &pool,
            company_id,
            fork_a.fork_id,
            fork_b.branch_ids[0],
            "gate",
            "wrong fork's branch",
        )
        .await
        .expect_err("a foreign branch cannot win");
        assert!(error.contains("this fork's executing branches"), "{error}");

        assert!(select_winner(
            &pool,
            company_id,
            fork_a.fork_id,
            fork_a.branch_ids[0],
            "gate",
            "   ",
        )
        .await
        .is_err());
    }

    async fn branch_run_bound_receipts(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events
              WHERE company_id = $1 AND action = 'run_fork_branch_run_bound'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("receipt count")
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn binding_a_run_to_a_branch_records_it_with_a_receipt(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let fork = fork_run(&pool, company_id, parent, 1, "operator-1", &branches())
            .await
            .expect("fork");
        let branch_run = run(&pool, company_id).await;

        let outcome = bind_branch_run(&pool, company_id, fork.branch_ids[0], branch_run, "runtime")
            .await
            .expect("bind");
        assert!(outcome.bound);

        let bound: Option<Uuid> = sqlx::query_scalar(
            "SELECT branch_run_id FROM company_os_run_fork_branches WHERE id = $1",
        )
        .bind(fork.branch_ids[0])
        .fetch_one(&pool)
        .await
        .expect("branch row");
        assert_eq!(bound, Some(branch_run));
        assert_eq!(branch_run_bound_receipts(&pool, company_id).await, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn rebinding_is_idempotent_and_a_different_run_is_refused(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let fork = fork_run(&pool, company_id, parent, 1, "operator-1", &branches())
            .await
            .expect("fork");
        let branch = fork.branch_ids[0];
        let run_a = run(&pool, company_id).await;
        let run_b = run(&pool, company_id).await;

        assert!(
            bind_branch_run(&pool, company_id, branch, run_a, "runtime")
                .await
                .expect("first bind")
                .bound
        );
        // Re-binding the same run is an idempotent no-op — no second receipt.
        assert!(
            !bind_branch_run(&pool, company_id, branch, run_a, "runtime")
                .await
                .expect("idempotent rebind")
                .bound
        );
        // A different run is refused; the branch stays bound to the first run.
        let error = bind_branch_run(&pool, company_id, branch, run_b, "runtime")
            .await
            .expect_err("different run refused");
        assert!(error.contains("different run"), "{error}");
        assert_eq!(branch_run_bound_receipts(&pool, company_id).await, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn only_an_executing_same_company_branch_can_bind(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let fork = fork_run(&pool, company_id, parent, 1, "operator-1", &branches())
            .await
            .expect("fork");

        // A settled (archived) branch cannot bind a run.
        select_winner(
            &pool,
            company_id,
            fork.fork_id,
            fork.branch_ids[0],
            "gate",
            "winner",
        )
        .await
        .expect("select");
        let loser = fork.branch_ids[1];
        let loser_run = run(&pool, company_id).await;
        let error = bind_branch_run(&pool, company_id, loser, loser_run, "runtime")
            .await
            .expect_err("archived branch cannot bind");
        assert!(error.contains("executing branch"), "{error}");

        // A run from another company cannot bind a branch here.
        let other_company = company(&pool).await;
        let foreign_run = run(&pool, other_company).await;
        let error = bind_branch_run(
            &pool,
            company_id,
            fork.branch_ids[0],
            foreign_run,
            "runtime",
        )
        .await
        .expect_err("cross-tenant run refused");
        // The winner is already settled, so 'executing' fails first; assert the
        // company guard on an executing branch of a second fork instead.
        assert!(error.contains("executing branch"), "{error}");
        let fork2 = {
            let mut other = branches();
            other[0].workspace_slug = "ws-x1".into();
            other[1].workspace_slug = "ws-x2".into();
            other[0].budget_scope = "fork/x1".into();
            other[1].budget_scope = "fork/x2".into();
            fork_run(&pool, company_id, parent, 2, "operator-1", &other)
                .await
                .expect("fork2")
        };
        let error = bind_branch_run(
            &pool,
            company_id,
            fork2.branch_ids[0],
            foreign_run,
            "runtime",
        )
        .await
        .expect_err("cross-tenant run refused");
        assert!(error.contains("different company"), "{error}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_binds_to_one_branch_yield_exactly_one_run(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let fork = fork_run(&pool, company_id, parent, 1, "operator-1", &branches())
            .await
            .expect("fork");
        let branch = fork.branch_ids[0];
        let run_a = run(&pool, company_id).await;
        let run_b = run(&pool, company_id).await;

        // Two runtimes race to bind the SAME branch to different runs. The
        // per-branch FOR UPDATE lock serializes them, so exactly one wins and the
        // other is refused — a branch can never end up bound to two runs.
        let (a, b) = tokio::join!(
            bind_branch_run(&pool, company_id, branch, run_a, "runtime-a"),
            bind_branch_run(&pool, company_id, branch, run_b, "runtime-b"),
        );
        let results = [a, b];
        let bound = results
            .iter()
            .filter(|result| matches!(result, Ok(binding) if binding.bound))
            .count();
        let refused = results.iter().filter(|result| result.is_err()).count();
        assert_eq!(
            bound, 1,
            "exactly one concurrent bind must win: {results:?}"
        );
        assert_eq!(refused, 1, "the losing bind must be refused: {results:?}");
        for result in &results {
            if let Err(error) = result {
                assert!(error.contains("different run"), "{error}");
            }
        }
        // The branch is bound to exactly one of the two runs, with one receipt.
        let bound_run: Option<Uuid> = sqlx::query_scalar(
            "SELECT branch_run_id FROM company_os_run_fork_branches WHERE id = $1",
        )
        .bind(branch)
        .fetch_one(&pool)
        .await
        .expect("branch row");
        assert!(bound_run == Some(run_a) || bound_run == Some(run_b));
        assert_eq!(branch_run_bound_receipts(&pool, company_id).await, 1);
    }

    fn broker_vault() -> (tempfile::TempDir, VcsBrokerVault) {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        for child in [
            "repositories",
            "staging",
            "published",
            "rewinds",
            "executables",
        ] {
            let path = root.path().join(child);
            std::fs::create_dir(&path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let id = std::fs::metadata(root.path()).unwrap();
        let vault = VcsBrokerVault::open(root.path(), id.uid(), id.gid()).unwrap();
        (root, vault)
    }

    async fn task(pool: &PgPool, company_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, title, display_number)
               VALUES ($1, 'Fork task', 1) RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("task")
    }

    async fn run_in_task(pool: &PgPool, company_id: Uuid, task_id: Uuid, status: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO agent_runs (company_id,task_id,status,finished_at) VALUES ($1,$2,$3,CASE WHEN $3='running' THEN NULL ELSE now() END) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(status)
        .fetch_one(pool)
        .await
        .expect("run")
    }

    fn branch_clone_request(
        company_id: Uuid,
        repository_id: Uuid,
        task_id: Uuid,
        run_id: Uuid,
        parent_slug: &str,
        clone_slug: &str,
    ) -> VcsBrokerCloneRequest {
        VcsBrokerCloneRequest {
            capability_hash: "c".repeat(64),
            company_id,
            repository_id,
            repository_generation: 7,
            task_id,
            run_id,
            agent_id: "branch-agent".into(),
            generation: 3,
            backend: VcsBackendKind::Git,
            parent_slug: parent_slug.to_owned(),
            clone_slug: clone_slug.to_owned(),
            force_fallback: true,
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn provision_branch_workspace_requires_a_matching_slug(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let fork = fork_run(&pool, company_id, parent, 1, "operator", &branches())
            .await
            .expect("fork");
        let (_root, vault) = broker_vault();
        // The branch's declared slug is "ws-conservative"; the request differs.
        let request = branch_clone_request(
            company_id,
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            &format!("workspace-{}", "a".repeat(32)),
            &format!("workspace-{}", "b".repeat(32)),
        );
        let error =
            provision_branch_workspace(&vault, &pool, company_id, fork.branch_ids[0], &request)
                .await
                .expect_err("mismatched slug refused");
        assert!(
            error.contains("does not match the requested clone"),
            "{error}"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn provision_branch_workspace_requires_an_executing_branch(pool: PgPool) {
        let company_id = company(&pool).await;
        let parent = run(&pool, company_id).await;
        let fork = fork_run(&pool, company_id, parent, 1, "operator", &branches())
            .await
            .expect("fork");
        // Settle the fork: branch[1] is archived and can no longer provision.
        select_winner(
            &pool,
            company_id,
            fork.fork_id,
            fork.branch_ids[0],
            "gate",
            "winner",
        )
        .await
        .expect("select");
        let (_root, vault) = broker_vault();
        let request = branch_clone_request(
            company_id,
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            &format!("workspace-{}", "a".repeat(32)),
            "ws-aggressive",
        );
        let error =
            provision_branch_workspace(&vault, &pool, company_id, fork.branch_ids[1], &request)
                .await
                .expect_err("archived branch refused");
        assert!(error.contains("executing branch"), "{error}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn provisioning_a_branch_workspace_clones_and_links(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id).await;
        let parent_run = run_in_task(&pool, company_id, task_id, "success").await;
        let branch_run = run_in_task(&pool, company_id, task_id, "running").await;
        let repository_id = Uuid::new_v4();
        let parent_slug = WorkspaceIdentity::new(
            RepositoryIdentity::new(company_id, repository_id),
            task_id,
            parent_run,
            "parent-agent",
            3,
        )
        .unwrap()
        .slug()
        .to_string();
        let branch_slug = WorkspaceIdentity::new(
            RepositoryIdentity::new(company_id, repository_id),
            task_id,
            branch_run,
            "branch-agent",
            3,
        )
        .unwrap()
        .slug()
        .to_string();

        // Broker DB context: register the repository (generation 7) and issue the
        // branch clone's OWN capability (agent `branch-agent`, generation 3, the
        // branch's governed slug).
        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'git',42,98,7,$4)")
            .bind(company_id)
            .bind(repository_id)
            .bind(format!("/broker/repositories/{repository_id}"))
            .bind("0".repeat(64))
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query(
            r#"SELECT company_vcs_workspace_admin_issue_capability(
               $1,$2,$3,7,$4,$5,'branch-agent',3,'git',$6, now() + interval '1 hour')"#,
        )
        .bind("c".repeat(64))
        .bind(company_id)
        .bind(repository_id)
        .bind(task_id)
        .bind(branch_run)
        .bind(&branch_slug)
        .execute(&mut *admin)
        .await
        .unwrap();
        admin.commit().await.unwrap();

        // Vault + a published parent workspace on disk (the thing to clone).
        let (_root, vault) = broker_vault();
        let parent_root = vault.published_root().join(&parent_slug);
        std::fs::create_dir(&parent_root).unwrap();
        std::fs::set_permissions(&parent_root, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(parent_root.join("file.txt"), "seed\n").unwrap();
        std::fs::set_permissions(
            parent_root.join("file.txt"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();

        // A fork whose first branch declares the governed clone slug.
        let specs = vec![
            ForkBranchSpec {
                label: "primary".into(),
                workspace_slug: branch_slug.clone(),
                budget_scope: "fork/primary".into(),
            },
            ForkBranchSpec {
                label: "alt".into(),
                workspace_slug: format!("workspace-{}", "e".repeat(32)),
                budget_scope: "fork/alt".into(),
            },
        ];
        let fork = fork_run(&pool, company_id, parent_run, 1, "operator", &specs)
            .await
            .expect("fork");

        let request = branch_clone_request(
            company_id,
            repository_id,
            task_id,
            branch_run,
            &parent_slug,
            &branch_slug,
        );
        let receipt =
            provision_branch_workspace(&vault, &pool, company_id, fork.branch_ids[0], &request)
                .await
                .expect("provision branch workspace");
        assert_eq!(receipt.clone_slug(), branch_slug);

        // The branch's isolated workspace exists as a governed clone on disk,
        // faithfully carrying the parent content.
        assert_eq!(
            std::fs::read_to_string(vault.published_root().join(&branch_slug).join("file.txt"))
                .unwrap(),
            "seed\n"
        );
        // The fork ledger records the branch -> clone link.
        let linked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events
              WHERE company_id = $1 AND action = 'run_fork_branch_workspace_provisioned'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(linked, 1);
        // And the y5x clone ledger registered the branch's governed clone.
        let clone_state: String = sqlx::query_scalar(
            "SELECT state FROM company_vcs_broker_workspace_clones
              WHERE company_id = $1 AND clone_workspace_slug = $2",
        )
        .bind(company_id)
        .bind(&branch_slug)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(clone_state, "created");
    }
}
