//! Company-scoped per-agent file ownership leases (bead
//! `hsm-agent-file-leases-vnz`).
//!
//! Leases are authoritative Postgres records, not advisory Git hooks.
//! Concurrency is settled transactionally: [`acquire`], [`acquire_rename`],
//! and [`renew`] each serialize on a per-(company, path) advisory lock before
//! touching a row, so two racing exclusive acquisitions cannot both win — one
//! gets the lease, the other gets a `conflict` receipt. [`release`] mutates
//! by unique `fence` alone; a `FOR UPDATE` row lock on that one row is
//! enough, since a fence names at most one lease, so it does not take the
//! path lock.
//!
//! Semantics, explicit:
//! - Conflict identity is `lower(path)` — case-insensitive on purpose, for
//!   Git checkouts on case-insensitive filesystems. Paths are stored as
//!   validated (`hsm_hashline::validate_path`, fail-closed, no fix-up).
//! - `exclusive` conflicts with any active exclusive or shared lease;
//!   `shared` conflicts with exclusive only; `advisory` never blocks and is
//!   never blocked (it exists to make intent visible and receipted).
//! - The `fence` is a successor-safe token: release/renew require the exact
//!   fence, so a stale owner cannot release or extend a successor's lease.
//! - Every exclusive acquisition bumps the per-(company, path) `generation`;
//!   hashline snapshots taken under an older lease fail `LeaseGenerationDrift`
//!   (or `LeaseFenceDrift` when a successor fence replaced the reviewed one)
//!   even if file content matches (the ABA case).
//! - Expiry is lazy: an active row past `expires_at` is treated as inactive
//!   by every check, but only [`acquire`] and [`acquire_rename`] receipt the
//!   expiry (via `reap_expired`) on their next call for that path — `renew`
//!   and `release` never call `reap_expired`.
//! - RENAME evasion is closed here: a rename mutates two paths, so
//!   [`acquire_rename`] takes EXCLUSIVE leases on both sides atomically or
//!   neither, and its two advisory locks are taken in sorted `path_key`
//!   order so opposing concurrent renames queue instead of deadlocking.
//! - SYMLINK evasion is NOT resolvable at this layer (leases are normalized
//!   path strings); the workspace boundary that reads and publishes bytes
//!   (`workspace_hashline`) resolves real paths under the governed root with
//!   containment before consulting leases.
//!
//! Registered on a live surface: the `hsm-native-vcs-git-jj-m0z` gate that
//! previously blocked this has CLOSED. `acquire`, `acquire_rename`,
//! `release`, and `active_lease` are called from `workspace_files`, whose
//! router is merged into the live HTTP surface in `http_api`, and
//! `workspace_hashline` (consumed by `vcs_broker`) also calls into this
//! module directly.

use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseMode {
    Exclusive,
    Shared,
    Advisory,
}

impl LeaseMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Exclusive => "exclusive",
            Self::Shared => "shared",
            Self::Advisory => "advisory",
        }
    }

    fn parse(raw: &str) -> Result<Self> {
        match raw {
            "exclusive" => Ok(Self::Exclusive),
            "shared" => Ok(Self::Shared),
            "advisory" => Ok(Self::Advisory),
            other => Err(anyhow!("unknown lease mode {other:?}")),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Lease {
    pub id: Uuid,
    pub company_id: Uuid,
    pub agent_id: String,
    pub path: String,
    pub mode: LeaseMode,
    pub fence: String,
    pub generation: i64,
    pub expires_at: DateTime<Utc>,
}

/// Outcome of an acquisition attempt. A conflict is a normal, receipted
/// outcome — not an error.
#[derive(Clone, Debug)]
pub enum AcquireOutcome {
    Acquired(Lease),
    Conflict {
        holder_agent_id: String,
        holder_mode: LeaseMode,
        holder_expires_at: DateTime<Utc>,
    },
}

pub struct AcquireRequest<'a> {
    pub company_id: Uuid,
    pub task_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub agent_id: &'a str,
    pub path: &'a str,
    pub mode: LeaseMode,
    pub ttl_seconds: i64,
}

fn path_key(path: &str) -> String {
    path.to_lowercase()
}

/// Serialize all lease mutations for one (company, path) inside the current
/// transaction. hashtextextended is stable within a Postgres major version,
/// which is all an intra-cluster advisory lock needs.
async fn lock_path(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    key: &str,
) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 42))")
        .bind(format!("{company_id}:{key}"))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    lease_id: Option<Uuid>,
    path: &str,
    agent_id: &str,
    event: &str,
    detail: serde_json::Value,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO company_os_agent_file_lease_events
             (company_id, lease_id, path, agent_id, event, detail)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(company_id)
    .bind(lease_id)
    .bind(path)
    .bind(agent_id)
    .bind(event)
    .bind(&detail)
    .execute(&mut **tx)
    .await?;
    // Project every transition into the canonical company-wide governance
    // store (same table other Company OS surfaces receipt into), so lease
    // activity is visible in the governance timeline, not only the dedicated
    // lease-events table. A conflict is a warning; everything else is info.
    let severity = if event == "conflict" {
        "warning"
    } else {
        "info"
    };
    sqlx::query(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity)
         VALUES ($1, $2, $3, 'agent_file_lease', $4, $5, $6)",
    )
    .bind(company_id)
    .bind(agent_id)
    .bind(format!("file_lease_{event}"))
    .bind(path)
    .bind(sqlx::types::Json(detail))
    .bind(severity)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Marks active-but-expired leases on this path as released and receipts
/// each expiry. Runs under the path lock.
async fn reap_expired(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    key: &str,
) -> Result<()> {
    let expired: Vec<(Uuid, String, String)> = sqlx::query_as(
        "UPDATE company_os_agent_file_leases
         SET released_at = now()
         WHERE company_id = $1 AND path_key = $2
           AND released_at IS NULL AND expires_at <= now()
         RETURNING id, agent_id, path",
    )
    .bind(company_id)
    .bind(key)
    .fetch_all(&mut **tx)
    .await?;
    for (id, agent_id, path) in expired {
        receipt(
            tx,
            company_id,
            Some(id),
            &path,
            &agent_id,
            "expire",
            json!({ "reason": "ttl elapsed" }),
        )
        .await?;
    }
    Ok(())
}

/// Attempts to acquire a lease. Fail-closed path validation, transactional
/// conflict check, generation bump on exclusive, receipts for both outcomes.
pub async fn acquire(pool: &PgPool, request: AcquireRequest<'_>) -> Result<AcquireOutcome> {
    hsm_hashline::validate_path(request.path).map_err(|error| anyhow!("{error}"))?;
    if request.agent_id.trim().is_empty() || request.agent_id.len() > 256 {
        return Err(anyhow!("agent_id must be 1..=256 non-blank bytes"));
    }
    if request.ttl_seconds < 1 || request.ttl_seconds > 24 * 3600 {
        return Err(anyhow!("lease ttl must be within 1s..=24h"));
    }
    let key = path_key(request.path);
    let mut tx = pool.begin().await?;
    lock_path(&mut tx, request.company_id, &key).await?;
    reap_expired(&mut tx, request.company_id, &key).await?;

    // Active holders that the requested mode conflicts with.
    let blocking: Option<(String, String, DateTime<Utc>)> = match request.mode {
        LeaseMode::Advisory => None,
        LeaseMode::Exclusive => {
            sqlx::query_as(
                "SELECT agent_id, mode, expires_at FROM company_os_agent_file_leases
             WHERE company_id = $1 AND path_key = $2 AND released_at IS NULL
               AND mode IN ('exclusive', 'shared')
             ORDER BY acquired_at LIMIT 1",
            )
            .bind(request.company_id)
            .bind(&key)
            .fetch_optional(&mut *tx)
            .await?
        }
        LeaseMode::Shared => {
            sqlx::query_as(
                "SELECT agent_id, mode, expires_at FROM company_os_agent_file_leases
             WHERE company_id = $1 AND path_key = $2 AND released_at IS NULL
               AND mode = 'exclusive'
             ORDER BY acquired_at LIMIT 1",
            )
            .bind(request.company_id)
            .bind(&key)
            .fetch_optional(&mut *tx)
            .await?
        }
    };
    if let Some((holder_agent_id, holder_mode, holder_expires_at)) = blocking {
        receipt(
            &mut tx,
            request.company_id,
            None,
            request.path,
            request.agent_id,
            "conflict",
            json!({
                "requested_mode": request.mode.as_str(),
                "holder_agent_id": holder_agent_id,
                "holder_mode": holder_mode,
            }),
        )
        .await?;
        tx.commit().await?;
        return Ok(AcquireOutcome::Conflict {
            holder_agent_id,
            holder_mode: LeaseMode::parse(&holder_mode)?,
            holder_expires_at,
        });
    }

    // Generation: exclusive acquisitions advance it; others observe it.
    let generation: i64 = if request.mode == LeaseMode::Exclusive {
        sqlx::query_scalar(
            "INSERT INTO company_os_agent_file_lease_paths (company_id, path_key, generation)
             VALUES ($1, $2, 1)
             ON CONFLICT (company_id, path_key)
             DO UPDATE SET generation = company_os_agent_file_lease_paths.generation + 1
             RETURNING generation",
        )
        .bind(request.company_id)
        .bind(&key)
        .fetch_one(&mut *tx)
        .await?
    } else {
        sqlx::query_scalar(
            "INSERT INTO company_os_agent_file_lease_paths (company_id, path_key, generation)
             VALUES ($1, $2, 0)
             ON CONFLICT (company_id, path_key)
             DO UPDATE SET generation = company_os_agent_file_lease_paths.generation
             RETURNING generation",
        )
        .bind(request.company_id)
        .bind(&key)
        .fetch_one(&mut *tx)
        .await?
    };

    let fence = Uuid::new_v4().to_string();
    // Compute expiry from Postgres's own clock (the same `now()` every
    // liveness check compares against: reap_expired, renew, active_lease_tx)
    // instead of the application clock, so app/DB clock skew cannot silently
    // shift the effective lease lifetime.
    let (id, expires_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
        "INSERT INTO company_os_agent_file_leases
             (company_id, task_id, run_id, agent_id, path, path_key, mode,
              fence, generation, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9,
                 now() + make_interval(secs => $10::double precision))
         RETURNING id, expires_at",
    )
    .bind(request.company_id)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(request.agent_id)
    .bind(request.path)
    .bind(&key)
    .bind(request.mode.as_str())
    .bind(&fence)
    .bind(generation)
    .bind(request.ttl_seconds)
    .fetch_one(&mut *tx)
    .await?;
    receipt(
        &mut tx,
        request.company_id,
        Some(id),
        request.path,
        request.agent_id,
        "acquire",
        json!({ "mode": request.mode.as_str(), "generation": generation }),
    )
    .await?;
    tx.commit().await?;
    Ok(AcquireOutcome::Acquired(Lease {
        id,
        company_id: request.company_id,
        agent_id: request.agent_id.to_owned(),
        path: request.path.to_owned(),
        mode: request.mode,
        fence,
        generation,
        expires_at,
    }))
}

/// Atomically acquires EXCLUSIVE leases on both sides of a rename.
///
/// A rename mutates two paths, so holding only one of them would let an agent
/// rename around someone else's lease — the "rename pairs evade conflicts"
/// hazard. This takes both or neither, in one transaction.
///
/// Deadlock safety: the two per-path advisory locks are taken in sorted
/// `path_key` order, so two agents renaming in opposite directions
/// (`a -> b` and `b -> a`) queue on the same first lock instead of deadlocking.
///
/// Returns [`AcquireOutcome::Conflict`] naming the blocking holder if EITHER
/// side is held; nothing is acquired in that case.
pub async fn acquire_rename(
    pool: &PgPool,
    company_id: Uuid,
    agent_id: &str,
    from_path: &str,
    to_path: &str,
    ttl_seconds: i64,
) -> Result<AcquireOutcome> {
    hsm_hashline::validate_path(from_path).map_err(|error| anyhow!("{error}"))?;
    hsm_hashline::validate_path(to_path).map_err(|error| anyhow!("{error}"))?;
    if agent_id.trim().is_empty() || agent_id.len() > 256 {
        return Err(anyhow!("agent_id must be 1..=256 non-blank bytes"));
    }
    if !(1..=24 * 3600).contains(&ttl_seconds) {
        return Err(anyhow!("lease ttl must be within 1s..=24h"));
    }
    let from_key = path_key(from_path);
    let to_key = path_key(to_path);
    if from_key == to_key {
        return Err(anyhow!(
            "rename source and destination resolve to the same path"
        ));
    }

    let mut tx = pool.begin().await?;
    // Deterministic lock order — the deadlock guard.
    let mut ordered = [(&from_key, from_path), (&to_key, to_path)];
    ordered.sort_by(|left, right| left.0.cmp(right.0));
    for (key, _) in &ordered {
        lock_path(&mut tx, company_id, key).await?;
    }
    for (key, _) in &ordered {
        reap_expired(&mut tx, company_id, key).await?;
    }

    // Either side being held by anyone blocks the whole rename.
    for (key, path) in &ordered {
        let blocking: Option<(String, String, DateTime<Utc>)> = sqlx::query_as(
            "SELECT agent_id, mode, expires_at FROM company_os_agent_file_leases
             WHERE company_id = $1 AND path_key = $2 AND released_at IS NULL
               AND mode IN ('exclusive', 'shared')
             ORDER BY acquired_at LIMIT 1",
        )
        .bind(company_id)
        .bind(*key)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((holder_agent_id, holder_mode, holder_expires_at)) = blocking {
            receipt(
                &mut tx,
                company_id,
                None,
                path,
                agent_id,
                "conflict",
                json!({
                    "operation": "rename",
                    "from": from_path,
                    "to": to_path,
                    "blocked_on": path,
                    "holder_agent_id": holder_agent_id,
                    "holder_mode": holder_mode,
                }),
            )
            .await?;
            tx.commit().await?;
            return Ok(AcquireOutcome::Conflict {
                holder_agent_id,
                holder_mode: LeaseMode::parse(&holder_mode)?,
                holder_expires_at,
            });
        }
    }

    // Both sides free: take exclusive on each, bumping both generations.
    // Expiry is computed from Postgres's `now()` (see `acquire`'s matching
    // comment) rather than the application clock; `now()` is fixed for the
    // whole transaction, so both sides get the identical expiry.
    let mut acquired: Vec<Lease> = Vec::with_capacity(2);
    for (key, path) in &ordered {
        let generation: i64 = sqlx::query_scalar(
            "INSERT INTO company_os_agent_file_lease_paths (company_id, path_key, generation)
             VALUES ($1, $2, 1)
             ON CONFLICT (company_id, path_key)
             DO UPDATE SET generation = company_os_agent_file_lease_paths.generation + 1
             RETURNING generation",
        )
        .bind(company_id)
        .bind(*key)
        .fetch_one(&mut *tx)
        .await?;
        let fence = Uuid::new_v4().to_string();
        let (id, expires_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
            "INSERT INTO company_os_agent_file_leases
                 (company_id, agent_id, path, path_key, mode, fence, generation, expires_at)
             VALUES ($1, $2, $3, $4, 'exclusive', $5, $6,
                     now() + make_interval(secs => $7::double precision))
             RETURNING id, expires_at",
        )
        .bind(company_id)
        .bind(agent_id)
        .bind(*path)
        .bind(*key)
        .bind(&fence)
        .bind(generation)
        .bind(ttl_seconds)
        .fetch_one(&mut *tx)
        .await?;
        receipt(
            &mut tx,
            company_id,
            Some(id),
            path,
            agent_id,
            "acquire",
            json!({
                "mode": "exclusive",
                "generation": generation,
                "operation": "rename",
                "from": from_path,
                "to": to_path,
            }),
        )
        .await?;
        acquired.push(Lease {
            id,
            company_id,
            agent_id: agent_id.to_owned(),
            path: (*path).to_owned(),
            mode: LeaseMode::Exclusive,
            fence,
            generation,
            expires_at,
        });
    }
    tx.commit().await?;
    // Report the source-side lease as the primary handle; the destination
    // lease is discoverable via `active_lease` and released independently.
    let source = acquired
        .into_iter()
        .find(|lease| path_key(&lease.path) == from_key)
        .ok_or_else(|| anyhow!("rename source lease missing after acquisition"))?;
    Ok(AcquireOutcome::Acquired(source))
}

/// Extends an unexpired lease. Requires the exact fence: a stale owner
/// cannot renew a successor's lease.
pub async fn renew(
    pool: &PgPool,
    company_id: Uuid,
    fence: &str,
    ttl_seconds: i64,
) -> Result<Lease> {
    if !(1..=24 * 3600).contains(&ttl_seconds) {
        return Err(anyhow!("lease ttl must be within 1s..=24h"));
    }
    let mut tx = pool.begin().await?;
    // The per-(company, path) advisory lock must be taken before any row
    // lock, matching acquire/acquire_rename's order, so a renew racing an
    // acquire at the TTL boundary cannot deadlock on opposing lock order.
    // path_key is immutable for a given lease, so reading it here without
    // FOR UPDATE is safe: it cannot change out from under this fence.
    let key: Option<String> = sqlx::query_scalar(
        "SELECT path_key FROM company_os_agent_file_leases
         WHERE company_id = $1 AND fence = $2
           AND released_at IS NULL AND expires_at > now()",
    )
    .bind(company_id)
    .bind(fence)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(key) = key else {
        return Err(anyhow!(
            "renew refused: no active unexpired lease under this fence"
        ));
    };
    lock_path(&mut tx, company_id, &key).await?;
    let row: Option<(Uuid, String, String, String, i64)> = sqlx::query_as(
        "SELECT id, agent_id, path, mode, generation
         FROM company_os_agent_file_leases
         WHERE company_id = $1 AND fence = $2
           AND released_at IS NULL AND expires_at > now()
         FOR UPDATE",
    )
    .bind(company_id)
    .bind(fence)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, agent_id, path, mode, generation)) = row else {
        return Err(anyhow!(
            "renew refused: no active unexpired lease under this fence"
        ));
    };
    // Every liveness check (reap_expired, this function's own SELECTs above,
    // active_lease_tx) compares expires_at against Postgres's now(); compute
    // the new expiry the same way so app/DB clock skew cannot silently
    // lengthen or shorten the lease.
    let expires_at: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE company_os_agent_file_leases
         SET renewed_at = now(), expires_at = now() + make_interval(secs => $1::double precision)
         WHERE id = $2
         RETURNING expires_at",
    )
    .bind(ttl_seconds)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    receipt(
        &mut tx,
        company_id,
        Some(id),
        &path,
        &agent_id,
        "renew",
        json!({ "ttl_seconds": ttl_seconds }),
    )
    .await?;
    tx.commit().await?;
    Ok(Lease {
        id,
        company_id,
        agent_id,
        path,
        mode: LeaseMode::parse(&mode)?,
        fence: fence.to_owned(),
        generation,
        expires_at,
    })
}

/// Releases a lease. Fence-checked: releasing with a stale fence is refused
/// and receipted, and cannot touch a successor's lease.
pub async fn release(pool: &PgPool, company_id: Uuid, fence: &str) -> Result<()> {
    let mut tx = pool.begin().await?;
    let row: Option<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id, agent_id, path FROM company_os_agent_file_leases
         WHERE company_id = $1 AND fence = $2 AND released_at IS NULL
         FOR UPDATE",
    )
    .bind(company_id)
    .bind(fence)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, agent_id, path)) = row else {
        return Err(anyhow!(
            "release refused: no active lease under this fence (stale fence cannot release a successor)"
        ));
    };
    sqlx::query("UPDATE company_os_agent_file_leases SET released_at = now() WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    receipt(
        &mut tx,
        company_id,
        Some(id),
        &path,
        &agent_id,
        "release",
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Releases every active lease `agent_id` holds in the company, in one
/// transaction, receipting each like [`release`]. Scoped to the holder's own
/// rows, so it cannot touch another agent's lease. Returns how many it
/// released (0 when the holder had none, which is not an error).
pub async fn release_agent(pool: &PgPool, company_id: Uuid, agent_id: &str) -> Result<usize> {
    let mut tx = pool.begin().await?;
    let released: Vec<(Uuid, String)> = sqlx::query_as(
        "UPDATE company_os_agent_file_leases SET released_at = now()
         WHERE company_id = $1 AND agent_id = $2 AND released_at IS NULL
         RETURNING id, path",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_all(&mut *tx)
    .await?;
    for (id, path) in &released {
        receipt(
            &mut tx,
            company_id,
            Some(*id),
            path,
            agent_id,
            "release",
            json!({ "reason": "holder released all" }),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(released.len())
}

/// The caller's active, unexpired lease on `path`, if any.
pub async fn active_lease(
    pool: &PgPool,
    company_id: Uuid,
    agent_id: &str,
    path: &str,
) -> Result<Option<Lease>> {
    let mut conn = pool.acquire().await?;
    active_lease_tx(&mut conn, company_id, agent_id, path).await
}

/// Transaction-aware variant of [`active_lease`] for callers that must
/// revalidate lease authority inside their own mutation transaction. This is a
/// plain snapshot read (no `FOR UPDATE`, deliberately, to add no lock-order
/// edge): it proves the lease was live at check time within the transaction,
/// not that it survives until commit — a release committing in that window is
/// not observed.
pub async fn active_lease_tx(
    conn: &mut sqlx::PgConnection,
    company_id: Uuid,
    agent_id: &str,
    path: &str,
) -> Result<Option<Lease>> {
    let key = path_key(path);
    let row: Option<(Uuid, String, String, i64, DateTime<Utc>)> = sqlx::query_as(
        "SELECT id, mode, fence, generation, expires_at
         FROM company_os_agent_file_leases
         WHERE company_id = $1 AND path_key = $2 AND agent_id = $3
           AND released_at IS NULL AND expires_at > now()
         ORDER BY acquired_at DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(&key)
    .bind(agent_id)
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|(id, mode, fence, generation, expires_at)| Lease {
        id,
        company_id,
        agent_id: agent_id.to_owned(),
        path: path.to_owned(),
        mode: LeaseMode::parse(&mode).unwrap_or(LeaseMode::Advisory),
        fence,
        generation,
        expires_at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Lease Co', '/tmp/agent-file-lease', '{}')
               RETURNING id"#,
        )
        .bind(format!("lease-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    fn request<'a>(
        company_id: Uuid,
        agent: &'a str,
        path: &'a str,
        mode: LeaseMode,
    ) -> AcquireRequest<'a> {
        AcquireRequest {
            company_id,
            task_id: None,
            run_id: None,
            agent_id: agent,
            path,
            mode,
            ttl_seconds: 600,
        }
    }

    async fn events(pool: &PgPool, company_id: Uuid) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT event FROM company_os_agent_file_lease_events
             WHERE company_id = $1 ORDER BY id",
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_exclusive_acquisition_has_exactly_one_winner(pool: PgPool) {
        let company_id = company(&pool).await;
        let mut handles = Vec::new();
        for index in 0..8 {
            let pool = pool.clone();
            handles.push(tokio::spawn(async move {
                let agent = format!("agent-{index}");
                let outcome = acquire(
                    &pool,
                    AcquireRequest {
                        company_id,
                        task_id: None,
                        run_id: None,
                        agent_id: &agent,
                        path: "src/lib.rs",
                        mode: LeaseMode::Exclusive,
                        ttl_seconds: 600,
                    },
                )
                .await
                .unwrap();
                matches!(outcome, AcquireOutcome::Acquired(_))
            }));
        }
        let mut winners = 0;
        for handle in handles {
            if handle.await.unwrap() {
                winners += 1;
            }
        }
        assert_eq!(winners, 1, "exactly one exclusive holder must win");
        // Every loser produced a conflict receipt.
        let log = events(&pool, company_id).await;
        assert_eq!(log.iter().filter(|e| *e == "acquire").count(), 1);
        assert_eq!(log.iter().filter(|e| *e == "conflict").count(), 7);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn conflict_matrix_and_case_insensitive_identity(pool: PgPool) {
        let company_id = company(&pool).await;
        let AcquireOutcome::Acquired(shared) = acquire(
            &pool,
            request(company_id, "a1", "Src/File.rs", LeaseMode::Shared),
        )
        .await
        .unwrap() else {
            panic!("shared should acquire")
        };
        // Second shared coexists.
        assert!(matches!(
            acquire(
                &pool,
                request(company_id, "a2", "src/file.rs", LeaseMode::Shared)
            )
            .await
            .unwrap(),
            AcquireOutcome::Acquired(_)
        ));
        // Exclusive conflicts with shared — including via case difference.
        assert!(matches!(
            acquire(
                &pool,
                request(company_id, "a3", "SRC/FILE.RS", LeaseMode::Exclusive)
            )
            .await
            .unwrap(),
            AcquireOutcome::Conflict { .. }
        ));
        // Advisory always proceeds.
        assert!(matches!(
            acquire(
                &pool,
                request(company_id, "a4", "src/file.rs", LeaseMode::Advisory)
            )
            .await
            .unwrap(),
            AcquireOutcome::Acquired(_)
        ));
        release(&pool, company_id, &shared.fence).await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stale_fence_cannot_release_or_renew_a_successor(pool: PgPool) {
        let company_id = company(&pool).await;
        let AcquireOutcome::Acquired(first) = acquire(
            &pool,
            request(company_id, "a1", "f.rs", LeaseMode::Exclusive),
        )
        .await
        .unwrap() else {
            panic!()
        };
        release(&pool, company_id, &first.fence).await.unwrap();
        let AcquireOutcome::Acquired(second) = acquire(
            &pool,
            request(company_id, "a2", "f.rs", LeaseMode::Exclusive),
        )
        .await
        .unwrap() else {
            panic!()
        };
        // The first (stale) fence can neither release nor renew.
        assert!(release(&pool, company_id, &first.fence).await.is_err());
        assert!(renew(&pool, company_id, &first.fence, 60).await.is_err());
        // Generation advanced across succession.
        assert!(second.generation > first.generation);
        // The successor's fence still works.
        renew(&pool, company_id, &second.fence, 60).await.unwrap();
        release(&pool, company_id, &second.fence).await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn expired_leases_are_reaped_with_receipts(pool: PgPool) {
        let company_id = company(&pool).await;
        let AcquireOutcome::Acquired(lease) = acquire(
            &pool,
            request(company_id, "a1", "f.rs", LeaseMode::Exclusive),
        )
        .await
        .unwrap() else {
            panic!()
        };
        // Force expiry.
        sqlx::query(
            "UPDATE company_os_agent_file_leases SET expires_at = now() - interval '1 second'
             WHERE id = $1",
        )
        .bind(lease.id)
        .execute(&pool)
        .await
        .unwrap();
        // Next acquisition on the path reaps and succeeds.
        assert!(matches!(
            acquire(
                &pool,
                request(company_id, "a2", "f.rs", LeaseMode::Exclusive)
            )
            .await
            .unwrap(),
            AcquireOutcome::Acquired(_)
        ));
        let log = events(&pool, company_id).await;
        assert!(log.contains(&"expire".to_owned()));
        // Expired fence is dead.
        assert!(renew(&pool, company_id, &lease.fence, 60).await.is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rename_cannot_evade_a_lease_on_either_side(pool: PgPool) {
        let company_id = company(&pool).await;
        // A holds the rename SOURCE — B's rename must be refused.
        let AcquireOutcome::Acquired(held) = acquire(
            &pool,
            request(company_id, "a1", "src/foo.rs", LeaseMode::Exclusive),
        )
        .await
        .unwrap() else {
            panic!("setup lease")
        };
        let blocked = acquire_rename(&pool, company_id, "b1", "src/foo.rs", "src/bar.rs", 600)
            .await
            .unwrap();
        assert!(
            matches!(&blocked, AcquireOutcome::Conflict { holder_agent_id, .. } if holder_agent_id == "a1"),
            "rename over a held source must conflict: {blocked:?}"
        );
        // Nothing was acquired on the destination either (all-or-nothing).
        assert!(active_lease(&pool, company_id, "b1", "src/bar.rs")
            .await
            .unwrap()
            .is_none());
        release(&pool, company_id, &held.fence).await.unwrap();

        // Now A holds the DESTINATION instead — still refused.
        let AcquireOutcome::Acquired(dest) = acquire(
            &pool,
            request(company_id, "a1", "src/bar.rs", LeaseMode::Exclusive),
        )
        .await
        .unwrap() else {
            panic!("setup dest lease")
        };
        let blocked = acquire_rename(&pool, company_id, "b1", "src/foo.rs", "src/bar.rs", 600)
            .await
            .unwrap();
        assert!(matches!(blocked, AcquireOutcome::Conflict { .. }));
        assert!(active_lease(&pool, company_id, "b1", "src/foo.rs")
            .await
            .unwrap()
            .is_none());
        release(&pool, company_id, &dest.fence).await.unwrap();

        // Both sides free: the rename takes BOTH.
        let AcquireOutcome::Acquired(source) =
            acquire_rename(&pool, company_id, "b1", "src/foo.rs", "src/bar.rs", 600)
                .await
                .unwrap()
        else {
            panic!("rename should acquire")
        };
        assert_eq!(source.path, "src/foo.rs");
        assert!(active_lease(&pool, company_id, "b1", "src/bar.rs")
            .await
            .unwrap()
            .is_some());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn opposing_concurrent_renames_do_not_deadlock(pool: PgPool) {
        let company_id = company(&pool).await;
        // a->b and b->a race. Sorted lock ordering means both transactions
        // take the SAME first advisory lock, so they queue on it instead of
        // each holding one and waiting on the other (the deadlock the guard
        // exists to prevent).
        //
        // Driven with `join!` on the test's own task rather than two detached
        // `tokio::spawn`s: the two renames still run concurrently and genuinely
        // contend on the advisory lock, but there is no detached task whose
        // scheduling and `JoinError` surface add a failure mode unrelated to
        // what is under test. This mirrors the sibling advisory-lock deadlock
        // test (`sender_and_idempotency_names_cannot_deadlock_advisory_locks`),
        // which is stable under parallel test threads where the prior
        // `spawn`-based form flaked. The bounded timeout is the real assertion
        // that there is NO deadlock: a guard regression surfaces here as a
        // fast, legible failure instead of hanging the whole test harness.
        let race = async {
            tokio::join!(
                acquire_rename(&pool, company_id, "agent-left", "x/a.rs", "x/b.rs", 600),
                acquire_rename(&pool, company_id, "agent-right", "x/b.rs", "x/a.rs", 600),
            )
        };
        let (left, right) = tokio::time::timeout(std::time::Duration::from_secs(30), race)
            .await
            .expect("opposing renames must resolve, not deadlock");
        let left = left.unwrap();
        let right = right.unwrap();
        let acquired = [&left, &right]
            .iter()
            .filter(|outcome| matches!(outcome, AcquireOutcome::Acquired(_)))
            .count();
        assert_eq!(
            acquired, 1,
            "exactly one opposing rename may win; got {acquired}"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rename_validates_paths_and_rejects_self_rename(pool: PgPool) {
        let company_id = company(&pool).await;
        assert!(
            acquire_rename(&pool, company_id, "a1", "a.rs", "a.rs", 600)
                .await
                .is_err(),
            "self-rename must be refused"
        );
        // Case-only rename collides under the case-insensitive path key.
        assert!(acquire_rename(&pool, company_id, "a1", "a.rs", "A.rs", 600)
            .await
            .is_err());
        assert!(
            acquire_rename(&pool, company_id, "a1", "../escape.rs", "b.rs", 600)
                .await
                .is_err()
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn transitions_project_into_the_canonical_governance_store(pool: PgPool) {
        let company_id = company(&pool).await;
        // Acquire (info) then a blocked exclusive (warning) on the same path.
        acquire(
            &pool,
            request(company_id, "a1", "f.rs", LeaseMode::Exclusive),
        )
        .await
        .unwrap();
        acquire(
            &pool,
            request(company_id, "a2", "f.rs", LeaseMode::Exclusive),
        )
        .await
        .unwrap();
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT action, subject_type, severity FROM governance_events
             WHERE company_id = $1 AND subject_type = 'agent_file_lease'
             ORDER BY id",
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert!(rows
            .iter()
            .any(|(action, _, severity)| action == "file_lease_acquire" && severity == "info"));
        assert!(rows
            .iter()
            .any(|(action, _, severity)| action == "file_lease_conflict" && severity == "warning"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn invalid_paths_are_refused_fail_closed(pool: PgPool) {
        let company_id = company(&pool).await;
        for bad in ["../escape.rs", "/abs.rs", "a\\b.rs", ""] {
            assert!(
                acquire(&pool, request(company_id, "a1", bad, LeaseMode::Advisory))
                    .await
                    .is_err(),
                "accepted: {bad:?}"
            );
        }
        assert!(events(&pool, company_id).await.is_empty());
    }
}
