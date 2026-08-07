//! Advisor notes for live runs (bead `hsm-run-advisor-role-bqb`, first slice).
//!
//! A watcher model that follows a run's event stream may post bounded
//! advisory notes — concerns, blockers, drift — into the run's channel.
//! **Advice is prose, never control**: this module exposes no mutation,
//! pause, or steering surface; a note is an ordinary receipted
//! `agent_channel` message whose sender is an explicit `advisor:`-prefixed
//! principal and whose attachment marks it as advisory, so downstream
//! consumers can weight or ignore it.
//!
//! This slice is the governed posting core: principal discipline, per-run
//! note budget, byte bounds, and run-scoped envelopes. The event-stream
//! subscription loop and model selection/cost gating through
//! `model_governance` compose above it in a later slice.
//!
//! Budget accounting is authoritative from the channel ledger itself (the
//! count of advisory messages this advisor already posted for this run), so
//! a crashed or restarted advisor cannot reset its budget.

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::agent_channel::{send_message, EnvelopeScope};

/// Marker prefix every advisor principal must carry. The prefix is identity
/// discipline, not authority: an advisor principal holds no capability beyond
/// channel membership.
pub const ADVISOR_PRINCIPAL_PREFIX: &str = "advisor:";

/// Attachment kind marking a message as advisory.
pub const ADVISOR_NOTE_KIND: &str = "run_advisor_note";

/// Company metadata key for the per-company advisor switch.
pub const ADVISOR_POLICY_KEY: &str = "run_advisor_enabled";

/// Environment fallback for [`ADVISOR_POLICY_KEY`].
pub const ADVISOR_POLICY_ENV: &str = "HSM_RUN_ADVISOR_ENABLED";

/// Whether this company has the run advisor switched on.
///
/// Off by default, and that default is deliberate in a way the identically
/// shaped `enforce_delegation` default is not. There, off-by-default is a
/// documented security gap, because the setting *withholds* a control. Here it
/// withholds nothing: the advisor holds no mutation capability, so a disabled
/// advisor costs no safety. What it does cost an operator is a second model
/// reading every run event and posting prose into run channels — money and
/// noise. Opting in to that is the operator's call, so silence means off.
///
/// Precedence matches every other company policy: company metadata, then the
/// environment default, then off.
pub async fn advisor_enabled_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
) -> Result<bool, sqlx::Error> {
    Ok(super::work_package_governance::policy_setting_named_tx(
        tx,
        company_id,
        ADVISOR_POLICY_KEY,
        ADVISOR_POLICY_ENV,
        // Feature toggle, not a security posture: stays off by default.
        false,
    )
    .await?
    .effective)
}

/// Pool wrapper over [`advisor_enabled_tx`].
pub async fn advisor_enabled(pool: &PgPool, company_id: Uuid) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let enabled = advisor_enabled_tx(&mut tx, company_id).await?;
    tx.rollback().await?;
    Ok(enabled)
}

/// Bounds for advisor notes on one run.
#[derive(Clone, Copy, Debug)]
pub struct AdvisorNotePolicy {
    /// Maximum advisory notes one advisor may post for one run.
    pub max_notes_per_run: u32,
    /// Maximum note body size in bytes (before posting).
    pub max_note_bytes: usize,
}

impl Default for AdvisorNotePolicy {
    fn default() -> Self {
        Self {
            max_notes_per_run: 8,
            max_note_bytes: 2 * 1024,
        }
    }
}

/// Outcome of posting one advisory note.
#[derive(Clone, Debug)]
pub struct AdvisorNoteOutcome {
    pub message_id: Uuid,
    /// Notes this advisor has now posted for this run (including this one).
    pub notes_used: u32,
}

/// Posts one bounded advisory note into `channel_id` for `run_id`.
///
/// The advisor must already be a member of the channel (membership is granted
/// through the ordinary governed channel surface, not here), and must carry
/// the `advisor:` principal prefix. The per-run budget is counted from the
/// channel ledger, so it survives advisor restarts and cannot be reset by the
/// caller.
///
/// # Errors
///
/// A message when the principal is not an advisor principal, the note is
/// empty/over-bound, the budget is exhausted, or the channel refuses the
/// send (non-membership, rate caps, and every other channel rule apply
/// unchanged — advice gets no special authority).
pub async fn post_advisor_note(
    pool: &PgPool,
    company_id: Uuid,
    channel_id: Uuid,
    run_id: Uuid,
    advisor_principal: &str,
    note: &str,
    policy: AdvisorNotePolicy,
) -> Result<AdvisorNoteOutcome, String> {
    if !advisor_principal.starts_with(ADVISOR_PRINCIPAL_PREFIX)
        || advisor_principal.len() <= ADVISOR_PRINCIPAL_PREFIX.len()
    {
        return Err(format!(
            "advisor notes require an `{ADVISOR_PRINCIPAL_PREFIX}`-prefixed principal"
        ));
    }
    let trimmed = note.trim();
    if trimmed.is_empty() {
        return Err("an advisor note must not be empty".to_owned());
    }
    if trimmed.len() > policy.max_note_bytes {
        return Err(format!(
            "advisor note of {} bytes exceeds the {}-byte bound",
            trimmed.len(),
            policy.max_note_bytes
        ));
    }

    // The per-company switch is checked HERE, in the one function every
    // advisory note goes through, rather than in each caller. A caller-side
    // check is a check somebody eventually forgets, and the failure mode is a
    // disabled company silently getting advisor traffic.
    //
    // Honest about what this is not: the switch is read on its own connection
    // and the send happens after, so an operator who disables the advisor
    // between the two can still see one in-flight note land. Closing that
    // window would mean holding a transaction across `send_message`, which
    // takes its own — the starvation shape hsm-20f exists to remove. A single
    // extra advisory note after a disable is a far smaller cost than that, and
    // the budget still bounds it.
    if !advisor_enabled(pool, company_id)
        .await
        .map_err(|error| format!("advisor policy lookup failed: {error}"))?
    {
        return Err(format!(
            "the run advisor is disabled for this company (set \
             work_package_policy.{ADVISOR_POLICY_KEY} or {ADVISOR_POLICY_ENV} to enable)"
        ));
    }

    // Authoritative budget: count this advisor's advisory messages for this
    // run from the ledger itself.
    let used: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM agent_channel_messages
            WHERE company_id = $1 AND channel_id = $2 AND sender = $3
              AND run_id = $4
              AND attachment_refs @> $5"#,
    )
    .bind(company_id)
    .bind(channel_id)
    .bind(advisor_principal)
    .bind(run_id)
    .bind(json!([{ "kind": ADVISOR_NOTE_KIND }]))
    .fetch_one(pool)
    .await
    .map_err(|error| format!("advisor budget lookup failed: {error}"))?;
    if used >= i64::from(policy.max_notes_per_run) {
        return Err(format!(
            "advisor note budget of {} for this run is exhausted",
            policy.max_notes_per_run
        ));
    }

    // One idempotency key per (advisor, run, ordinal): a crash-retry of the
    // same ordinal collapses instead of double-posting.
    let ordinal = used + 1;
    let idempotency_key = format!("advisor-note-{run_id}-{advisor_principal}-{ordinal}");
    let scope = EnvelopeScope {
        task_id: None,
        run_id: Some(run_id),
        attempt: None,
        bead_id: None,
    };
    // Attachments are references only (channel rule) — the advisor identity
    // and ordinal travel in the reference URI.
    let attachment_refs = json!([{
        "kind": ADVISOR_NOTE_KIND,
        "ref": format!(
            "company-os://runs/{run_id}/advisor-notes/{}/{ordinal}",
            urlencoding::encode(advisor_principal)
        ),
    }]);
    let (message, _created) = send_message(
        pool,
        company_id,
        channel_id,
        advisor_principal,
        &idempotency_key,
        trimmed,
        attachment_refs,
        &scope,
    )
    .await
    .map_err(|error| format!("advisor note refused by the channel: {error}"))?;

    Ok(AdvisorNoteOutcome {
        message_id: message.id,
        notes_used: u32::try_from(ordinal).unwrap_or(u32::MAX),
    })
}

#[cfg(test)]
mod tests {
    use super::super::agent_channel::{add_named_channel_member, ensure_channel, ChannelSpec};
    use super::*;

    /// A company with the advisor SWITCHED ON.
    ///
    /// The switch is off by default, so every test about note mechanics has to
    /// opt in — otherwise it would pass by being refused at the switch and
    /// prove nothing about the thing it names. `company_advisor_disabled` is
    /// the deliberate opposite, used only by the switch tests.
    async fn company(pool: &PgPool) -> Uuid {
        let company_id = company_advisor_disabled(pool).await;
        sqlx::query(
            "UPDATE companies SET metadata = jsonb_set(
                 COALESCE(metadata, '{}'::jsonb), '{work_package_policy}',
                 COALESCE(metadata->'work_package_policy', '{}'::jsonb)
                   || jsonb_build_object($2::text, true), true)
             WHERE id = $1",
        )
        .bind(company_id)
        .bind(ADVISOR_POLICY_KEY)
        .execute(pool)
        .await
        .expect("enable advisor");
        company_id
    }

    async fn company_advisor_disabled(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Advisor Co', '/tmp/advisor', '{}')
               RETURNING id"#,
        )
        .bind(format!("advisor-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    async fn advisor_channel(pool: &PgPool, company_id: Uuid) -> Uuid {
        let channel = ensure_channel(
            pool,
            company_id,
            &ChannelSpec::Named("run-42".into()),
            "operator-1",
        )
        .await
        .expect("channel");
        add_named_channel_member(
            pool,
            company_id,
            channel.id,
            "advisor:watcher-1",
            "operator-1",
        )
        .await
        .expect("advisor membership");
        channel.id
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_advisor_note_is_a_receipted_run_scoped_channel_message(pool: PgPool) {
        let company_id = company(&pool).await;
        let channel_id = advisor_channel(&pool, company_id).await;
        let run_id = Uuid::new_v4();
        let outcome = post_advisor_note(
            &pool,
            company_id,
            channel_id,
            run_id,
            "advisor:watcher-1",
            "the run is re-fetching the same file in a loop",
            AdvisorNotePolicy::default(),
        )
        .await
        .expect("advisor note");
        assert_eq!(outcome.notes_used, 1);

        let (sender, stored_run, refs): (String, Option<Uuid>, serde_json::Value) = sqlx::query_as(
            "SELECT sender, run_id, attachment_refs FROM agent_channel_messages
                  WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(outcome.message_id)
        .fetch_one(&pool)
        .await
        .expect("stored note");
        assert_eq!(sender, "advisor:watcher-1");
        assert_eq!(stored_run, Some(run_id));
        assert_eq!(refs[0]["kind"], ADVISOR_NOTE_KIND);
        let reference = refs[0]["ref"].as_str().unwrap();
        assert!(reference.contains(&run_id.to_string()));
        assert!(reference.contains("advisor%3Awatcher-1"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_per_run_budget_is_ledger_authoritative_and_exhausts(pool: PgPool) {
        let company_id = company(&pool).await;
        let channel_id = advisor_channel(&pool, company_id).await;
        let run_id = Uuid::new_v4();
        let policy = AdvisorNotePolicy {
            max_notes_per_run: 2,
            ..AdvisorNotePolicy::default()
        };
        for expected in 1..=2u32 {
            let outcome = post_advisor_note(
                &pool,
                company_id,
                channel_id,
                run_id,
                "advisor:watcher-1",
                &format!("note {expected}"),
                policy,
            )
            .await
            .expect("budgeted note");
            assert_eq!(outcome.notes_used, expected);
        }
        let error = post_advisor_note(
            &pool,
            company_id,
            channel_id,
            run_id,
            "advisor:watcher-1",
            "one too many",
            policy,
        )
        .await
        .expect_err("budget must exhaust");
        assert!(error.contains("exhausted"), "{error}");

        // A DIFFERENT run has its own budget.
        post_advisor_note(
            &pool,
            company_id,
            channel_id,
            Uuid::new_v4(),
            "advisor:watcher-1",
            "fresh run, fresh budget",
            policy,
        )
        .await
        .expect("independent per-run budget");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn non_advisor_principals_empty_and_oversized_notes_are_refused(pool: PgPool) {
        let company_id = company(&pool).await;
        let channel_id = advisor_channel(&pool, company_id).await;
        let run_id = Uuid::new_v4();
        let policy = AdvisorNotePolicy::default();

        for (principal, note) in [("watcher-1", "no prefix"), ("advisor:", "empty suffix")] {
            let error = post_advisor_note(
                &pool, company_id, channel_id, run_id, principal, note, policy,
            )
            .await
            .expect_err("principal discipline");
            assert!(error.contains("advisor:"), "{error}");
        }
        assert!(post_advisor_note(
            &pool,
            company_id,
            channel_id,
            run_id,
            "advisor:watcher-1",
            "   ",
            policy
        )
        .await
        .is_err());
        let oversized = "x".repeat(policy.max_note_bytes + 1);
        let error = post_advisor_note(
            &pool,
            company_id,
            channel_id,
            run_id,
            "advisor:watcher-1",
            &oversized,
            policy,
        )
        .await
        .expect_err("byte bound");
        assert!(error.contains("bound"), "{error}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_non_member_advisor_is_refused_by_the_channel_not_privileged(pool: PgPool) {
        let company_id = company(&pool).await;
        let channel_id = advisor_channel(&pool, company_id).await;
        let error = post_advisor_note(
            &pool,
            company_id,
            channel_id,
            Uuid::new_v4(),
            "advisor:unaffiliated",
            "I should not be able to post here",
            AdvisorNotePolicy::default(),
        )
        .await
        .expect_err("non-member advisor must be refused");
        assert!(
            error.contains("refused by the channel"),
            "advice gets no special channel authority: {error}"
        );
    }

    /// The switch defaults OFF, and the refusal happens before the note is
    /// posted rather than after.
    ///
    /// Asserting the error string alone would be vacuous — a typo in the
    /// channel name produces a refusal too. So this also proves nothing landed
    /// in the channel: an advisor that is refused but still writes is exactly
    /// the failure an operator turning the switch off is trying to prevent.
    #[sqlx::test(migrations = "./migrations")]
    async fn an_advisor_is_disabled_by_default_and_posts_nothing(pool: PgPool) {
        let company_id = company_advisor_disabled(&pool).await;
        let channel_id = advisor_channel(&pool, company_id).await;
        let run_id = Uuid::new_v4();

        assert!(
            !advisor_enabled(&pool, company_id)
                .await
                .expect("policy read"),
            "a company that has never set the key must read as disabled"
        );

        let error = post_advisor_note(
            &pool,
            company_id,
            channel_id,
            run_id,
            "advisor:watcher-1",
            "this must not be posted",
            AdvisorNotePolicy::default(),
        )
        .await
        .expect_err("a disabled advisor must be refused");
        assert!(
            error.contains("disabled for this company"),
            "the refusal must name the switch, not something else: {error}"
        );

        let posted: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM agent_channel_messages
              WHERE company_id = $1 AND channel_id = $2 AND run_id = $3",
        )
        .bind(company_id)
        .bind(channel_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("count");
        assert_eq!(posted, 0, "a refused advisor must leave no message behind");
    }

    /// The switch is a switch in both directions: the same call that was
    /// refused above succeeds once an operator enables it, so the refusal is
    /// attributable to the policy and not to some unrelated precondition.
    #[sqlx::test(migrations = "./migrations")]
    async fn enabling_the_switch_admits_the_same_note(pool: PgPool) {
        let company_id = company_advisor_disabled(&pool).await;
        let channel_id = advisor_channel(&pool, company_id).await;
        let run_id = Uuid::new_v4();
        let post = |company_id, channel_id, run_id| {
            post_advisor_note(
                &pool,
                company_id,
                channel_id,
                run_id,
                "advisor:watcher-1",
                "same note, both times",
                AdvisorNotePolicy::default(),
            )
        };

        post(company_id, channel_id, run_id)
            .await
            .expect_err("refused while disabled");

        sqlx::query(
            "UPDATE companies SET metadata = jsonb_set(
                 COALESCE(metadata, '{}'::jsonb), '{work_package_policy}',
                 COALESCE(metadata->'work_package_policy', '{}'::jsonb)
                   || jsonb_build_object($2::text, true), true)
             WHERE id = $1",
        )
        .bind(company_id)
        .bind(ADVISOR_POLICY_KEY)
        .execute(&pool)
        .await
        .expect("enable advisor");

        let outcome = post(company_id, channel_id, run_id)
            .await
            .expect("admitted once enabled");
        assert_eq!(outcome.notes_used, 1);
    }

    /// One company's switch does not reach another's. The advisor is a
    /// per-company capability, and a global read of the key would hand every
    /// tenant whatever the first one chose.
    #[sqlx::test(migrations = "./migrations")]
    async fn the_switch_does_not_leak_across_companies(pool: PgPool) {
        let enabled = company(&pool).await;
        let disabled = company_advisor_disabled(&pool).await;
        assert!(advisor_enabled(&pool, enabled).await.expect("policy read"));
        assert!(!advisor_enabled(&pool, disabled).await.expect("policy read"));
    }
}
