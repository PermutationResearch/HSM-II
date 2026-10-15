//! Explicit host-resolved desktop ceiling. Ordinary grants remain unchanged.

use super::{issue, sign_claims, signing_key, GrantRequest, SignedGrant};

pub const DESKTOP_MCP_TOOLS: [&str; 2] =
    ["company_os_desktop_observe", "company_os_desktop_computer"];

/// The host must resolve `enabled` from local operator configuration and the
/// requesting run. Merely requesting these tools is never sufficient authority.
pub fn issue_with_desktop_control(
    signing_material: &[u8],
    request: GrantRequest,
    enabled: bool,
) -> Result<SignedGrant, String> {
    let grant = issue(signing_material, request)?;
    if !enabled {
        return Ok(grant);
    }
    let mut claims = grant.claims;
    claims
        .mcp_tools
        .extend(DESKTOP_MCP_TOOLS.map(str::to_owned));
    claims.native_tools.push("desktop_control".into());
    sign_claims(&signing_key(signing_material)?, claims)
}

/// Server-resolved task authority admits only the five world builder tools.
/// `world_enabled` must be derived from the canonical task policy, never caller input.
pub fn issue_with_task_world_control(
    signing_material: &[u8],
    request: GrantRequest,
    desktop_enabled: bool,
    world_enabled: bool,
) -> Result<SignedGrant, String> {
    if world_enabled && request.task_id.is_none() {
        return Err("world builder grant requires canonical task binding".into());
    }
    let grant = issue_with_desktop_control(signing_material, request, desktop_enabled)?;
    if !world_enabled {
        return Ok(grant);
    }
    let mut claims = grant.claims;
    // The HTTP host requires this transport scope in addition to the exact
    // signed tool ceiling and the actor's existing tool delegations.
    claims.scopes.push("company_os:tools".into());
    claims.mcp_tools.extend(
        [
            "company_world_inspect",
            "company_world_history",
            "company_world_propose",
            "company_world_repair",
            "company_world_call",
        ]
        .map(str::to_owned),
    );
    sign_claims(&signing_key(signing_material)?, claims)
}
