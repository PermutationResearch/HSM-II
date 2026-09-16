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
