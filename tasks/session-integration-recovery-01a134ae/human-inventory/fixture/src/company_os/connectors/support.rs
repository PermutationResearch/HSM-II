use serde_json::{json, Value};

/// Catalog presence, local configuration and registry trust are not provider
/// lifecycle evidence. Until that evidence is admitted, usable rows are preview.
pub(super) fn classify(mut row: Value) -> Value {
    let unavailable = row
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| !matches!(status, "available" | "active" | "enabled"));
    row["support_class"] = json!(if unavailable {
        "unavailable"
    } else {
        "preview"
    });
    row["support_reason"] = json!(if unavailable {
        "This connector is disabled in the effective catalog."
    } else {
        "Provider consent, expiry, revocation and recovery verification is pending."
    });
    row
}

#[cfg(test)]
mod tests {
    use crate::console::ConsoleState;
    use axum::extract::{Path, State};

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn catalog_never_promotes_configuration_to_provider_support(pool: sqlx::PgPool) {
        let company: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('support-classification','Support classification') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        sqlx::query("UPDATE company_mcp_connectors SET status='disabled' WHERE connector_key='github' AND company_id IS NULL")
            .execute(&pool).await.unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/connector-support"),
            Some(pool),
        );
        let response = super::super::get_connector_catalog(State(state), Path(company))
            .await
            .unwrap()
            .0;
        let templates = response["templates"].as_array().unwrap();
        assert!(!templates.is_empty());
        for template in templates {
            let expected = if template["key"] == "github" {
                "unavailable"
            } else {
                "preview"
            };
            assert_eq!(
                template["support_class"], expected,
                "{} must expose its verified support class",
                template["key"]
            );
            assert!(template["support_reason"]
                .as_str()
                .is_some_and(|value| !value.is_empty()));
        }
    }
}
