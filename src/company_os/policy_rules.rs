//! One interpretation of company policy-rule rows for HTTP and intelligence callers.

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

/// Missing amount cannot satisfy an amount-bounded rule. A missing rule always
/// requires an administrator, regardless of which caller asks the question.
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
              AND ($4::float8 IS NOT NULL OR (amount_min IS NULL AND amount_max IS NULL))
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

    #[sqlx::test(migrations = "./migrations")]
    async fn no_match_and_amount_bands_have_one_fail_closed_meaning(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(format!("policy-parity-{}", Uuid::new_v4().simple()))
        .fetch_one(&pool)
        .await
        .unwrap();
        let missing = evaluate(&pool, company_id, "spend", "high", Some(50.0))
            .await
            .unwrap();
        assert_eq!(missing.decision_mode, "admin_required");
        assert!(missing.matched_rule.is_none());

        sqlx::query(
            "INSERT INTO policy_rules(company_id,action_type,risk_level,amount_min,amount_max,decision_mode) VALUES($1,'spend','high',100,200,'blocked')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        for amount in [None, Some(50.0), Some(201.0)] {
            let result = evaluate(&pool, company_id, "spend", "high", amount)
                .await
                .unwrap();
            assert_eq!(result.decision_mode, "admin_required", "amount={amount:?}");
            assert!(result.matched_rule.is_none(), "amount={amount:?}");
        }
        for amount in [Some(100.0), Some(150.0), Some(200.0)] {
            let result = evaluate(&pool, company_id, "spend", "high", amount)
                .await
                .unwrap();
            assert_eq!(result.decision_mode, "blocked", "amount={amount:?}");
            assert!(result.matched_rule.is_some(), "amount={amount:?}");
        }

        let signal =
            super::super::intelligence_signals::evaluate_policy(&pool, company_id, "spend", 0.7)
                .await
                .unwrap();
        assert_eq!(signal.decision_mode, "admin_required");
        assert!(signal.requires_human);
    }
}
