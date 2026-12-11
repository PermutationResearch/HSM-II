from pathlib import Path
root=Path('/Users/cno/hyper-stigmergic-morphogenesisII/tasks/session-integration-recovery-01a134ae/human-inventory/fixture')
p=root/'scripts/company-os-mutation-auth-inventory.mjs';s=p.read_text();a=s.index('const humanAuthorityProof = ');b=s.index('const humanAuthorityProperty = ',a)
s=s[:a]+r'''// This lookup owns restricted column reads and all five row locks. Runtime
// authority must not depend on direct SELECT/FOR SHARE privileges on those tables.
const humanAuthorityRoutine = latestIssuerDefinition('company_human_decider_authority_lock')
function protectedHumanExecutionProven() {
  // Ignore examples in SQL literals/comments when inspecting effective GRANTs.
  const code = issuerMigrationSql.replace(/--[^\n]*/g, '').replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/'(?:''|[^'])*'/g, "''")
  const signature = 'public\\.company_human_decider_authority_lock\\s*\\(\\s*UUID\\s*,\\s*UUID\\s*,\\s*TEXT\\s*,\\s*BOOLEAN\\s*\\)'
  const privileges = new Map([['public', true]])
  for (const match of code.matchAll(new RegExp(
    `\\b(GRANT|REVOKE)\\s+(?:EXECUTE|ALL(?:\\s+PRIVILEGES)?)\\s+ON\\s+FUNCTION\\s+${signature}\\s+(TO|FROM)\\s+([^;]+);`, 'gi',
  ))) {
    if ((match[1].toUpperCase() === 'GRANT') !== (match[2].toUpperCase() === 'TO')) return false
    for (const role of match[3].split(',')) {
      privileges.set(role.trim().replace(/^"|"$/g, '').toLowerCase(), match[1].toUpperCase() === 'GRANT')
    }
  }
  const owners = [...code.matchAll(new RegExp(
    `\\bALTER\\s+FUNCTION\\s+${signature}\\s+OWNER\\s+TO\\s+([A-Za-z_][A-Za-z0-9_]*);`, 'gi',
  ))]
  // Without ALTER OWNER, the repository's migration capability is the creator;
  // actual ownership remains a required five-role runtime assertion.
  return privileges.get('public') === false && privileges.get('hsm_company_runtime') === true
    && [...privileges].every(([role, granted]) => !granted || ['hsm_company_runtime', 'hsm_company_migration_owner'].includes(role))
    && (owners.length === 0 || owners.at(-1)[1] === 'hsm_company_migration_owner')
}
const standingHumanAuthority = humanAuthorityDefinitions?.get('standing_grant_issuer_authority_tx')
const humanAuthorityProof = Boolean(humanAuthority) && Boolean(humanAuthoritySql) && Boolean(standingHumanAuthority)
  && /Transaction\s*<'?_?/.test(humanAuthority.params)
  && /^\{\s*human_decider_authority_tx\s*\(\s*tx\s*,\s*company_id\s*,\s*actor\s*,\s*governance\s*,\s*true\s*\)\s*\.await\s*\}$/.test(humanAuthority.body.trim())
  && /human_decider_authority_tx\s*\(\s*tx\s*,\s*company_id\s*,\s*actor\s*,\s*governance\s*,\s*false\s*\)/.test(maskRustTrivia(standingHumanAuthority.fn?.body ?? standingHumanAuthority.body))
  && /role_is_owner_or_admin\(&authority\.role\)/.test(standingHumanAuthority.body)
  && /Transaction\s*<'?_?/.test(humanAuthoritySql.params)
  && /require_unexpired_token\s*:\s*bool/.test(humanAuthoritySql.params)
  && /!=\s*Some\(actor\)/.test(humanAuthoritySql.body)
  && /FROM company_human_decider_authority_lock\(\$1,\$2,\$3,\$4\)/.test(humanAuthoritySql.body)
  && /\.bind\(company_id\)\s*\.bind\(token_id\)\s*\.bind\(actor\)\s*\.bind\(require_unexpired_token\)/.test(humanAuthoritySql.body)
  && Boolean(humanAuthorityRoutine)
  && /RETURNS TABLE\(membership_id UUID, human_identity_id UUID, role TEXT\)/.test(humanAuthorityRoutine[1])
  && /LANGUAGE plpgsql VOLATILE SECURITY DEFINER/.test(humanAuthorityRoutine[1])
  && /SET search_path = pg_catalog, public/.test(humanAuthorityRoutine[1])
  && [
    /PERFORM public\.company_authority_assert_tenant\(p_company_id\);/,
    /SELECT membership\.id, identity\.id, membership\.role/,
    /membership\.company_id=token\.company_id/,
    /membership\.id=token\.principal_id/,
    /identity\.id=membership\.human_identity_id/,
    /device_authorization\.company_id=token\.company_id/,
    /device_authorization\.id=token\.device_authorization_id/,
    /device_authorization\.membership_id=membership\.id/,
    /device\.id=device_authorization\.device_id/,
    /device\.human_identity_id=membership\.human_identity_id/,
    /WHERE token\.company_id=p_company_id AND token\.id=p_token_id/,
    /token\.principal=p_actor AND token\.principal_kind='human_membership'/,
    /token\.status='active' AND token\.revoked_at IS NULL/,
    /AND \(NOT p_require_unexpired_token OR token\.expires_at IS NULL OR token\.expires_at>clock_timestamp\(\)\)/,
    /token\.authorization_version=membership\.authorization_version/,
    /membership\.status='active' AND identity\.status='active'/,
    /device_authorization\.status='active'/,
    /device_authorization\.expires_at>clock_timestamp\(\)/,
    /device\.status='active'/,
    /FOR SHARE OF token,membership,identity,device_authorization,device;/,
  ].every((pattern) => pattern.test(humanAuthorityRoutine[2]))
  && protectedHumanExecutionProven()
'''+s[b:];s=s.replace('maskRustTrivia(standingHumanAuthority.fn?.body ?? standingHumanAuthority.body)','maskRustTrivia(standingHumanAuthority.body)');p.write_text(s)
# Extend source-only adversaries; each starts from a green copied fixture.
p=root/'scripts/company-os-mutation-auth-inventory.test.mjs';s=p.read_text();anchor="  ['device liveness',";s=s.replace(anchor,"  ['role projection', 'SELECT membership.id, identity.id, membership.role', \"SELECT membership.id, identity.id, 'owner'::text\"],\n"+anchor,1)
s+='''

test('protected human authority cannot acquire runtime ownership', () => {
  withFixture(({ fixture }) => {
    writeFileSync(join(fixture, 'migrations/99999999999999__runtime_human_authority_owner.sql'),
      'ALTER FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) OWNER TO hsm_company_runtime;\\n')
    assertGateRejects(fixture, 'human-membership-approval')
  })
})

test('protected human authority proof follows its newest SQL body', () => {
  withFixture(({ fixture }) => {
    const source = readFileSync(join(fixture, 'migrations/20261013020300__human_decider_authority_lock.sql'), 'utf8')
    writeFileSync(join(fixture, 'migrations/99999999999999__weakened_human_authority.sql'),
      source.replace('CREATE FUNCTION', 'CREATE OR REPLACE FUNCTION')
        .replace('FOR SHARE OF token,membership,identity,device_authorization,device', 'FOR SHARE OF token'))
    assertGateRejects(fixture, 'human-membership-approval')
  })
})
''';p.write_text(s)
