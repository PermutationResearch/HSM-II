//! Host-owned admitted authority for fresh application tokens; never model input.
use crate::company_os::{
    extension_trust::{mint_capability_token, CapabilityTokenContext},
    work_package_governance::principal_identity_ref_tx,
};
use chrono::Duration;
use hsm_api_contract::extension::{
    CapabilityGrant, CapabilityToken, EffectClass, ExtensionResourceScope,
};
use serde::Deserialize;
use sqlx::PgPool;
use std::io::Read;
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct ApplicationAuthority {
    company_id: Uuid,
    principal_id: Uuid,
    principal_token_id: Uuid,
    principal: String,
}
tokio::task_local! { static ADMITTED: ApplicationAuthority; }

impl ApplicationAuthority {
    pub(crate) async fn capture(
        pool: &PgPool,
        company_id: Uuid,
        principal: &crate::harness::PrincipalRef,
    ) -> Result<Option<Self>, String> {
        if std::env::var_os("HSM_COMPANY_OS_APPLICATION_BINDINGS_FILE").is_none()
            || principal.token_id.is_none()
        {
            return Ok(None);
        }
        let principal_token_id = Uuid::parse_str(
            principal
                .token_id
                .as_deref()
                .ok_or("authenticated principal token identity required")?,
        )
        .map_err(|_| "invalid authenticated principal token identity")?;
        let mut tx = pool
            .begin()
            .await
            .map_err(|_| "application principal lookup unavailable")?;
        let identity = principal_identity_ref_tx(&mut tx, company_id, &principal.principal)
            .await
            .map_err(|_| "application principal lookup unavailable")?;
        tx.commit()
            .await
            .map_err(|_| "application principal lookup unavailable")?;
        Ok(identity.map(|(_, principal_id)| Self {
            company_id,
            principal_id,
            principal_token_id,
            principal: principal.principal.clone(),
        }))
    }
}

pub(crate) async fn with_authority<F: std::future::Future>(
    authority: Option<ApplicationAuthority>,
    future: F,
) -> F::Output {
    match authority {
        Some(authority) => ADMITTED.scope(authority, future).await,
        None => future.await,
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    company_id: Uuid,
    extension_row_id: Uuid,
    namespaces: Vec<String>,
}

/// Returns None only when this host has not configured automatic bindings.
pub(crate) async fn token(
    namespace: &str,
    application: &str,
    action: &serde_json::Value,
) -> Result<Option<CapabilityToken>, String> {
    let Ok(path) = std::env::var("HSM_COMPANY_OS_APPLICATION_BINDINGS_FILE") else {
        return Ok(None);
    };
    let authority = ADMITTED
        .try_with(Clone::clone)
        .map_err(|_| "application requires an authenticated admitted principal")?;
    let gateway = crate::company_os::model_gateway::peek_active()
        .ok_or("application requires an admitted run")?;
    if authority.company_id != gateway.company_id {
        return Err("application authority company mismatch".into());
    }
    let file = std::fs::File::open(path).map_err(|_| "application host bindings unavailable")?;
    let mut bytes = Vec::new();
    file.take(64 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "application host bindings unavailable")?;
    if bytes.len() > 64 * 1024 {
        return Err("application host bindings exceed limit".into());
    }
    let bindings: Vec<Binding> =
        serde_json::from_slice(&bytes).map_err(|_| "invalid application host bindings")?;
    let selected: Vec<_> = bindings
        .iter()
        .filter(|binding| {
            binding.company_id == authority.company_id
                && binding
                    .namespaces
                    .iter()
                    .any(|allowed| allowed == namespace)
        })
        .collect();
    if selected.len() != 1 {
        return Err("application namespace has no unique host binding".into());
    }
    let mut tx =
        company_os_core::database::begin_tenant_transaction(&gateway.pool, authority.company_id)
            .await
            .map_err(|_| "application principal lookup unavailable")?;
    // This existing definer lookup rechecks expiry/revocation and locks only
    // the captured token. Keep the lock through minting so revocation cannot
    // interleave between this admission check and token issuance.
    let token_principal: Option<String> =
        sqlx::query_scalar("SELECT company_principal_token_lock_for_rotation($1,$2)")
            .bind(authority.company_id)
            .bind(authority.principal_token_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| "application principal token lookup unavailable")?;
    if token_principal.as_deref() != Some(authority.principal.as_str()) {
        return Err(
            "application admitted principal token is expired, revoked or mismatched".into(),
        );
    }
    let current = principal_identity_ref_tx(&mut tx, authority.company_id, &authority.principal)
        .await
        .map_err(|_| "application principal lookup unavailable")?;
    if current.map(|(_, id)| id) != Some(authority.principal_id) {
        return Err("application principal is no longer active".into());
    }
    let mut resources = vec![ExtensionResourceScope::Exact {
        resource_type: "extension_state".into(),
        resource_id: format!("{namespace}/{application}"),
    }];
    if action.get("action").and_then(serde_json::Value::as_str) == Some("fork") {
        let target = action
            .get("target_application_id")
            .and_then(serde_json::Value::as_str)
            .ok_or("fork target required")?;
        if target.is_empty()
            || target.len() > 128
            || !target
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
        {
            return Err("invalid fork target".into());
        }
        resources.push(ExtensionResourceScope::Exact {
            resource_type: "extension_state".into(),
            resource_id: format!("{namespace}/{target}"),
        });
    }
    let mut grants = vec![CapabilityGrant {
        capability: "state:read".into(),
        effect: EffectClass::ReadOnly,
        resources: resources.clone(),
    }];
    if !matches!(
        action.get("action").and_then(serde_json::Value::as_str),
        Some("inspect" | "preview")
    ) {
        grants.push(CapabilityGrant {
            capability: "state:write".into(),
            effect: EffectClass::DatabaseMutation,
            resources,
        });
    }
    let context = CapabilityTokenContext {
        company_id: gateway.company_id,
        principal_id: authority.principal_id,
        task_id: gateway.task_id,
        run_id: Some(gateway.run_id),
    };
    let token = mint_capability_token(
        &gateway.pool,
        selected[0].extension_row_id,
        context,
        &grants,
        Duration::minutes(2),
    )
    .await
    .map_err(|_| "application host binding is not trusted, granted, or currently admissible")?;
    tx.commit()
        .await
        .map_err(|_| "application principal lookup unavailable")?;
    Ok(Some(token))
}
