//! Company OS-owned authority binding for governed WASI host operations.
//!
//! The Component supplies only a neutral operation DTO. PostgreSQL, tenant,
//! principal, run, extension row, generation, and capability-token authority
//! stay in this immutable broker and never enter guest memory.

use hsm_api_contract::extension::{
    CapabilityToken, EXTENSION_HOST_OPERATION_RESPONSE_SCHEMA, ExtensionHostOperation,
    ExtensionHostOperationResponse,
};
use hsm_extension_wasi_runtime::AsyncHostOperationHandler;
use sqlx::PgPool;
use std::{future::Future, pin::Pin};
use uuid::Uuid;

use super::extension_trust::CapabilityTokenContext;

#[derive(Clone)]
pub struct CompanyOsWasiStateBroker {
    pool: PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: CapabilityToken,
}

impl CompanyOsWasiStateBroker {
    pub fn new(
        pool: PgPool,
        context: CapabilityTokenContext,
        extension_row_id: Uuid,
        token: CapabilityToken,
    ) -> Result<Self, String> {
        if context.company_id != token.company_id
            || context.principal_id != token.principal_id
            || context.task_id != token.task_id
            || context.run_id != token.run_id
        {
            return Err("WASI broker context does not match capability token authority".into());
        }
        if context.run_id.is_none() {
            return Err("WASI broker requires a run-bound capability token".into());
        }
        Ok(Self {
            pool,
            context,
            extension_row_id,
            token,
        })
    }

    async fn invoke(
        &self,
        operation: ExtensionHostOperation,
    ) -> Result<ExtensionHostOperationResponse, String> {
        let request_id = operation.request_id();
        let result = match operation {
            ExtensionHostOperation::StateGet {
                namespace,
                state_key,
                ..
            } => super::extension_host_dispatch::dispatch_state_get_with_token(
                &self.pool,
                self.context,
                self.extension_row_id,
                &self.token,
                &namespace,
                &state_key,
            )
            .await
            .map_err(|error| error.to_string())?,
        };
        Ok(ExtensionHostOperationResponse {
            schema: EXTENSION_HOST_OPERATION_RESPONSE_SCHEMA.into(),
            request_id,
            accepted: true,
            result: serde_json::to_value(result).map_err(|error| error.to_string())?,
            error: None,
        })
    }
}

impl AsyncHostOperationHandler for CompanyOsWasiStateBroker {
    fn invoke_async(
        &self,
        operation: ExtensionHostOperation,
    ) -> Pin<
        Box<dyn Future<Output = Result<ExtensionHostOperationResponse, String>> + Send + 'static>,
    > {
        let broker = self.clone();
        Box::pin(async move { broker.invoke(operation).await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use hsm_api_contract::extension::{
        CapabilityGrant, EXTENSION_HOST_OPERATION_SCHEMA, EffectClass, ExtensionResourceScope,
    };
    use serde_json::json;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'WASI Broker Co') RETURNING id",
        )
        .bind(format!("wasi-broker-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn trusted_extension(
        pool: &PgPool,
        company_id: Uuid,
    ) -> super::super::extension_trust::ExtensionRow {
        let manifest = json!({
            "apiVersion": "hsm.extension.manifest.v1",
            "kind": "Extension",
            "metadata": {
                "id": "ext.wasi.state",
                "version": "1.0.0",
                "publisher": "wasi-test"
            },
            "spec": {
                "type": "wasi_component",
                "protocol": "hsm-extension/1",
                "capabilities": [
                    {
                        "id": "state:read",
                        "effect": "read_only",
                        "idempotencyRequired": false,
                        "verificationRequired": false
                    },
                    {
                        "id": "state:write",
                        "effect": "database_mutation",
                        "idempotencyRequired": true,
                        "verificationRequired": true
                    }
                ],
                "permissions": {},
                "schemas": {},
                "lifecycle": {},
                "governance": {}
            }
        });
        let hash = super::super::extension_trust::canonical_manifest_hash(&manifest);
        let staged = super::super::extension_trust::register_extension(
            pool,
            company_id,
            &manifest,
            &hash,
            false,
            &[],
        )
        .await
        .unwrap();
        super::super::extension_trust::grant_capabilities(
            pool,
            company_id,
            staged.id,
            &["state:read", "state:write"],
        )
        .await
        .unwrap();
        super::super::extension_trust::transition_extension(
            pool, company_id, staged.id, "reviewed", None,
        )
        .await
        .unwrap();
        super::super::extension_trust::transition_extension(
            pool,
            company_id,
            staged.id,
            "trusted",
            Some("operator@example.test"),
        )
        .await
        .unwrap()
    }

    async fn run(pool: &PgPool, company_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','wasi-broker-test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    fn resource(namespace: &str, state_key: &str) -> ExtensionResourceScope {
        ExtensionResourceScope::Exact {
            resource_type: "extension_state".into(),
            resource_id: format!("{namespace}/{state_key}"),
        }
    }

    fn operation(namespace: &str, state_key: &str) -> ExtensionHostOperation {
        ExtensionHostOperation::StateGet {
            schema: EXTENSION_HOST_OPERATION_SCHEMA.into(),
            request_id: Uuid::new_v4(),
            namespace: namespace.into(),
            state_key: state_key.into(),
        }
    }

    #[test]
    fn broker_type_exposes_no_guest_supplied_authority_constructor() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<CompanyOsWasiStateBroker>();
        let operation = serde_json::json!({
            "operation": "state_get",
            "schema": "hsm.extension.host_operation.v1",
            "requestId": Uuid::new_v4(),
            "namespace": "cache",
            "stateKey": "customer_42",
            "token": "guest-controlled"
        });
        assert!(serde_json::from_value::<ExtensionHostOperation>(operation).is_err());
    }

    #[sqlx::test(migrations = false)]
    async fn live_broker_enforces_resource_tenant_and_revocation(pool: PgPool) {
        let migrations = std::env::var("HSM_COMMITTED_MIGRATIONS_DIR")
            .expect("HSM_COMMITTED_MIGRATIONS_DIR must name a reviewed migration snapshot");
        sqlx::migrate::Migrator::new(std::path::Path::new(&migrations))
            .await
            .unwrap()
            .run(&pool)
            .await
            .unwrap();
        let company_id = company(&pool).await;
        let extension = trusted_extension(&pool, company_id).await;
        let context = CapabilityTokenContext {
            company_id,
            principal_id: Uuid::new_v4(),
            task_id: None,
            run_id: Some(run(&pool, company_id).await),
        };
        let write_token = super::super::extension_trust::mint_capability_token(
            &pool,
            extension.id,
            context,
            &[CapabilityGrant {
                capability: "state:write".into(),
                effect: EffectClass::DatabaseMutation,
                resources: vec![resource("cache", "customer_42")],
            }],
            Duration::minutes(5),
        )
        .await
        .unwrap();
        super::super::extension_state::put_state_cas(
            &pool,
            context,
            extension.id,
            &write_token,
            "cache",
            "customer_42",
            None,
            json!({"status": "cached"}),
        )
        .await
        .unwrap();
        let read_token = super::super::extension_trust::mint_capability_token(
            &pool,
            extension.id,
            context,
            &[CapabilityGrant {
                capability: "state:read".into(),
                effect: EffectClass::ReadOnly,
                resources: vec![resource("cache", "customer_42")],
            }],
            Duration::minutes(5),
        )
        .await
        .unwrap();
        let broker =
            CompanyOsWasiStateBroker::new(pool.clone(), context, extension.id, read_token.clone())
                .unwrap();
        let response = broker
            .invoke(operation("cache", "customer_42"))
            .await
            .unwrap();
        assert_eq!(response.result["value"]["status"], "cached");
        assert!(
            broker
                .invoke(operation("cache", "customer_43"))
                .await
                .is_err()
        );

        let foreign_company = company(&pool).await;
        let foreign_context = CapabilityTokenContext {
            company_id: foreign_company,
            ..context
        };
        assert!(
            CompanyOsWasiStateBroker::new(
                pool.clone(),
                foreign_context,
                extension.id,
                read_token.clone(),
            )
            .is_err()
        );

        let token_id = Uuid::parse_str(&read_token.token_id).unwrap();
        assert!(
            super::super::extension_trust::revoke_capability_token(&pool, company_id, token_id,)
                .await
                .unwrap()
        );
        assert!(
            broker
                .invoke(operation("cache", "customer_42"))
                .await
                .is_err()
        );
    }
}
