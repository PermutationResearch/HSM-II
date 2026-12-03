//! One interpretation of `policy_rules` rows for every caller.
//!
//! Ported from the stranded Codex snapshot a65ae6c8 (codex/authority-boundaries-rest),
//! with one deliberate tightening. Before this module the HTTP evaluator let a
//! request WITHOUT an amount satisfy an amount-banded rule, so an `auto` rule
//! banded 0–100 auto-approved a request that never stated its amount, and the
//! intelligence evaluator ignored bands entirely and defaulted to `auto` when
//! nothing matched. Both now share these rules:
//!
//! * a missing amount cannot satisfy an amount-banded `auto` rule;
//! * a missing amount still matches a banded `blocked` / `admin_required` rule,
//!   because the request may well fall inside that band (the Codex version
//!   skipped those too, downgrading a banded block to `admin_required`);
//! * no matching rule means `admin_required`.

use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub(crate) struct PolicyRuleRow {
    pub id: Uuid,
    pub company_id: Uuid,
    pub action_type: String,
    pub risk_level: String,
    pub amount_min: Option<f64>,
    pub amount_max: Option<f64>,
    pub decision_mode: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug)]
pub(crate) struct PolicyEvaluation {
    pub decision_mode: String,
    pub matched_rule: Option<PolicyRuleRow>,
    pub reason: &'static str,
}

/// The most restrictive rule matching `action_type`, `risk_level` and
/// `amount`, or `admin_required` when none matches.
pub(crate) async fn evaluate(
    pool: &PgPool,
    company_id: Uuid,
    action_type: &str,
    risk_level: &str,
    amount: Option<f64>,
) -> Result<PolicyEvaluation, sqlx::Error> {
    let matched_rule = sqlx::query_as::<_, PolicyRuleRow>(
        r#"SELECT id, company_id, action_type, risk_level,
                  amount_min::float8 AS amount_min, amount_max::float8 AS amount_max,
                  decision_mode, created_at::text, updated_at::text
             FROM policy_rules
            WHERE company_id=$1 AND action_type=$2 AND risk_level=$3
              AND ($4::float8 IS NOT NULL
                   OR (amount_min IS NULL AND amount_max IS NULL)
                   OR decision_mode <> 'auto')
              AND ($4::float8 IS NULL OR amount_min IS NULL OR amount_min <= $4::float8)
              AND ($4::float8 IS NULL OR amount_max IS NULL OR amount_max >= $4::float8)
            ORDER BY CASE decision_mode
                       WHEN 'blocked' THEN 0
                       WHEN 'admin_required' THEN 1
                       ELSE 2
                     END,
                     amount_min DESC NULLS LAST, created_at, id
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(action_type.trim().to_ascii_lowercase())
    .bind(risk_level)
    .bind(amount)
    .fetch_optional(pool)
    .await?;
    let decision_mode = matched_rule
        .as_ref()
        .map(|rule| rule.decision_mode.clone())
        .unwrap_or_else(|| "admin_required".to_string());
    Ok(PolicyEvaluation {
        decision_mode,
        reason: if matched_rule.is_some() {
            "matched_company_rule"
        } else {
            "no_matching_rule_default_admin_required"
        },
        matched_rule,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("policy-parity-{}", Uuid::new_v4().simple()))
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn rule(pool: &PgPool, company_id: Uuid, min: Option<f64>, max: Option<f64>, mode: &str) {
        sqlx::query(
            "INSERT INTO policy_rules(company_id,action_type,risk_level,amount_min,amount_max,decision_mode) \
             VALUES($1,'spend','high',$2::float8,$3::float8,$4)",
        )
        .bind(company_id)
        .bind(min)
        .bind(max)
        .bind(mode)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn no_matching_rule_requires_an_administrator(pool: PgPool) {
        let company_id = seed_company(&pool).await;
        let missing = evaluate(&pool, company_id, "spend", "high", Some(50.0))
            .await
            .unwrap();
        assert_eq!(missing.decision_mode, "admin_required");
        assert!(missing.matched_rule.is_none());
        let signal =
            super::super::intelligence_signals::evaluate_policy(&pool, company_id, "spend", 0.7)
                .await
                .unwrap();
        assert_eq!(signal.decision_mode, "admin_required");
        assert!(signal.allowed && signal.requires_human);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_missing_amount_cannot_satisfy_an_auto_band(pool: PgPool) {
        let company_id = seed_company(&pool).await;
        rule(&pool, company_id, Some(0.0), Some(100.0), "auto").await;
        let unstated = evaluate(&pool, company_id, "spend", "high", None)
            .await
            .unwrap();
        assert_eq!(unstated.decision_mode, "admin_required");
        assert!(unstated.matched_rule.is_none());
        let in_band = evaluate(&pool, company_id, "spend", "high", Some(40.0))
            .await
            .unwrap();
        assert_eq!(in_band.decision_mode, "auto");
        let signal =
            super::super::intelligence_signals::evaluate_policy(&pool, company_id, "spend", 0.7)
                .await
                .unwrap();
        assert_eq!(
            signal.decision_mode, "admin_required",
            "signals carry no amount, so an auto band cannot approve them"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_restrictive_band_still_applies_when_the_amount_is_missing(pool: PgPool) {
        let company_id = seed_company(&pool).await;
        rule(&pool, company_id, Some(100.0), Some(200.0), "blocked").await;
        let unstated = evaluate(&pool, company_id, "spend", "high", None)
            .await
            .unwrap();
        assert_eq!(unstated.decision_mode, "blocked");
        for amount in [50.0, 201.0] {
            let outside = evaluate(&pool, company_id, "spend", "high", Some(amount))
                .await
                .unwrap();
            assert_eq!(outside.decision_mode, "admin_required", "amount={amount}");
        }
        for amount in [100.0, 150.0, 200.0] {
            let inside = evaluate(&pool, company_id, "spend", "high", Some(amount))
                .await
                .unwrap();
            assert_eq!(inside.decision_mode, "blocked", "amount={amount}");
        }
    }
}
