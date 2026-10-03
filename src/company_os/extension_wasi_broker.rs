//! Company OS-owned authority binding for governed WASI host operations.
//!
//! The Component supplies only a neutral operation DTO. PostgreSQL, tenant,
//! principal, run, extension row, generation, and capability-token authority
//! stay in this immutable broker and never enter guest memory.

use hsm_api_contract::extension::{
    CapabilityToken, EXTENSION_HOST_OPERATION_RESPONSE_SCHEMA, ExtensionHostOperation,
    ExtensionHostOperationResponse,
};
use hsm_extension_sdk::{ExtensionLifecycleRequest, ExtensionLifecycleResponse};
use hsm_extension_wasi_runtime::{AsyncComponentRuntime, AsyncHostOperationHandler, SandboxLimits};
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

/// A governed Component runtime with immutable Company OS authority.
///
/// Construction is the only supported production composition seam: the guest
/// receives no token or tenant identity, lifecycle requests must match the
/// bound extension version, and authority is revalidated before guest code and
/// again at every host operation. Effect implementations remain in the
/// token-aware dispatch layer, preserving their receipt and reconciliation
/// state machines.
pub struct CompanyOsGovernedWasiRuntime {
    runtime: AsyncComponentRuntime,
    broker: CompanyOsWasiStateBroker,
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

    /// Admit a Component and bind this broker as its sole host-operation
    /// handler. Components with any other import are rejected by the runtime.
    pub fn bind_component(
        self,
        component_bytes: &[u8],
        limits: SandboxLimits,
    ) -> Result<CompanyOsGovernedWasiRuntime, String> {
        let runtime =
            AsyncComponentRuntime::with_host_handler(component_bytes, limits, self.clone())?;
        Ok(CompanyOsGovernedWasiRuntime {
            runtime,
            broker: self,
        })
    }

    async fn authorize_lifecycle_request(
        &self,
        request: &ExtensionLifecycleRequest,
    ) -> Result<(), String> {
        if request.extension_id != self.token.extension_id
            || request.extension_version != self.token.extension_version
        {
            return Err(
                "WASI lifecycle request does not match the brokered extension identity".into(),
            );
        }
        let run_id = self
            .context
            .run_id
            .ok_or_else(|| "WASI broker requires a run-bound capability token".to_string())?;
        super::extension_host_dispatch::authorize_token_identity_for_host(
            &self.pool,
            self.context,
            self.extension_row_id,
            self.token.generation_epoch,
            run_id,
            &self.token,
        )
        .await
        .map_err(|error| error.to_string())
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

impl CompanyOsGovernedWasiRuntime {
    /// Invoke one lifecycle attempt after rechecking the durable token, tenant,
    /// run, extension row, trust generation, and kill-switch authority.
    pub async fn invoke(
        &self,
        generation: u64,
        request: &ExtensionLifecycleRequest,
    ) -> Result<ExtensionLifecycleResponse, String> {
        self.broker.authorize_lifecycle_request(request).await?;
        self.runtime.invoke_async(generation, request).await
    }

    /// Cancel only the exact active invocation attempt.
    #[must_use]
    pub fn cancel(&self, generation: u64, invocation_id: Uuid) -> bool {
        self.runtime.cancel(generation, invocation_id)
    }

    /// Report whether the exact invocation attempt currently owns the runtime.
    #[must_use]
    pub fn is_active(&self, generation: u64, invocation_id: Uuid) -> bool {
        self.runtime.is_active(generation, invocation_id)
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
    use hsm_extension_sdk::{EXTENSION_LIFECYCLE_SCHEMA, ExtensionLifecycleMethod};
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

    fn host_operation_component(host_request: &str, lifecycle_response: &str) -> Vec<u8> {
        let escaped_host_request = host_request
            .bytes()
            .map(|byte| format!("\\{:02x}", byte))
            .collect::<String>();
        let escaped_lifecycle_response = lifecycle_response
            .bytes()
            .map(|byte| format!("\\{:02x}", byte))
            .collect::<String>();
        wat::parse_str(format!(
            r#"(component
                (type $handle-type (func (param "request" string) (result string)))
                (import "{import_name}" (instance $host
                    (export "invoke" (func (type $handle-type)))))
                (alias export $host "invoke" (func $invoke))
                (core module $allocator
                    (memory (export "memory") 8)
                    (data (i32.const 8) "{escaped_host_request}")
                    (data (i32.const 131072) "{escaped_lifecycle_response}")
                    (global $next (mut i32) (i32.const 196608))
                    (func (export "realloc") (param i32 i32 i32 i32) (result i32)
                        (local $result i32)
                        global.get $next
                        local.tee $result
                        local.get 3
                        i32.add
                        i32.const 15
                        i32.add
                        i32.const -16
                        i32.and
                        global.set $next
                        local.get $result))
                (core instance $allocator-instance (instantiate $allocator))
                (core func $invoke-lowered
                    (canon lower (func $invoke)
                        (memory $allocator-instance "memory")
                        (realloc (func $allocator-instance "realloc"))))
                (core module $wrapper
                    (import "" "invoke" (func $invoke (param i32 i32 i32)))
                    (import "" "memory" (memory 8))
                    (func (export "handle") (param i32 i32) (result i32)
                        i32.const 8
                        i32.const {host_request_length}
                        i32.const 2048
                        call $invoke
                        i32.const 4096
                        i32.const 131072
                        i32.store
                        i32.const 4096
                        i32.const {lifecycle_response_length}
                        i32.store offset=4
                        i32.const 4096))
                (core instance $wrapper-instance
                    (instantiate $wrapper
                        (with "" (instance
                            (export "invoke" (func $invoke-lowered))
                            (export "memory" (memory $allocator-instance "memory"))))))
                (func (export "handle") (type $handle-type)
                    (canon lift (core func $wrapper-instance "handle")
                        (memory $allocator-instance "memory")
                        (realloc (func $allocator-instance "realloc")))))"#,
            import_name = hsm_extension_wasi_runtime::HOST_OPERATIONS_IMPORT,
            host_request_length = host_request.len(),
            lifecycle_response_length = lifecycle_response.len(),
        ))
        .unwrap()
    }

    #[test]
    fn broker_type_exposes_no_guest_supplied_authority_constructor() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<CompanyOsWasiStateBroker>();
        assert_send_sync::<CompanyOsGovernedWasiRuntime>();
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

    #[test]
    fn governed_runtime_composition_rejects_an_invalid_component() {
        let company_id = Uuid::new_v4();
        let principal_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let context = CapabilityTokenContext {
            company_id,
            principal_id,
            task_id: None,
            run_id: Some(run_id),
        };
        let token = CapabilityToken {
            schema: hsm_api_contract::extension::EXTENSION_TOKEN_SCHEMA.into(),
            token_id: Uuid::new_v4().to_string(),
            company_id,
            principal_id,
            task_id: None,
            run_id: Some(run_id),
            extension_id: "ext.wasi.state".into(),
            extension_version: "1.0.0".into(),
            grants: vec![CapabilityGrant {
                capability: "state:read".into(),
                effect: EffectClass::ReadOnly,
                resources: vec![resource("cache", "customer_42")],
            }],
            audience: "hsm-extension-host".into(),
            issued_at: chrono::Utc::now(),
            expires_at: chrono::Utc::now() + Duration::minutes(5),
            generation_epoch: 1,
            delegable: false,
        };
        let pool = PgPool::connect_lazy("postgres://localhost/hsm_wasi_test").unwrap();
        let broker = CompanyOsWasiStateBroker::new(pool, context, Uuid::new_v4(), token).unwrap();

        let error = broker
            .bind_component(
                b"not a WebAssembly component",
                hsm_extension_wasi_runtime::SandboxLimits::default(),
            )
            .err()
            .expect("invalid component admission must fail");
        assert!(!error.is_empty());
    }

    #[sqlx::test(migrations = false)]
    async fn live_broker_enforces_resource_tenant_and_revocation(pool: PgPool) {
        // A reviewed-snapshot lane can point these tests at a committed migration
        // tree via `HSM_COMMITTED_MIGRATIONS_DIR`. Unset, the crate's own
        // `migrations/` is the reviewed set, so the suite runs unattended like
        // every other `#[sqlx::test(migrations = "./migrations")]` case here.
        let migrations = std::env::var("HSM_COMMITTED_MIGRATIONS_DIR")
            .unwrap_or_else(|_| format!("{}/migrations", env!("CARGO_MANIFEST_DIR")));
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

        let invocation_id = Uuid::new_v4();
        let lifecycle_request_id = Uuid::new_v4();
        let host_request = serde_json::to_string(&operation("cache", "customer_42")).unwrap();
        let lifecycle_response = json!({
            "schema": EXTENSION_LIFECYCLE_SCHEMA,
            "requestId": lifecycle_request_id,
            "method": "invoke",
            "accepted": true,
            "terminal": false,
            "invocationId": invocation_id,
            "payload": {"governedHostOperationCompleted": true}
        })
        .to_string();
        let runtime = broker
            .clone()
            .bind_component(
                &host_operation_component(&host_request, &lifecycle_response),
                SandboxLimits::default(),
            )
            .unwrap();
        let lifecycle_request = ExtensionLifecycleRequest {
            schema: EXTENSION_LIFECYCLE_SCHEMA.into(),
            request_id: lifecycle_request_id,
            method: ExtensionLifecycleMethod::Invoke,
            extension_id: read_token.extension_id.clone(),
            extension_version: read_token.extension_version.clone(),
            invocation_id: Some(invocation_id),
            payload: serde_json::Value::Null,
        };
        let lifecycle_result = runtime.invoke(1, &lifecycle_request).await.unwrap();
        assert_eq!(
            lifecycle_result.payload["governedHostOperationCompleted"],
            true
        );

        let mut wrong_extension = lifecycle_request.clone();
        wrong_extension.extension_id = "ext.wasi.neighbor".into();
        assert!(runtime.invoke(2, &wrong_extension).await.is_err());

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
        assert!(runtime.invoke(2, &lifecycle_request).await.is_err());
    }
}
