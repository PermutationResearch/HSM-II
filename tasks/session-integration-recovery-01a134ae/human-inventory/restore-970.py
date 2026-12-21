from pathlib import Path
import shutil,json,hashlib
root=Path('/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-01a134ae/checkout');proposal=Path('/Users/cno/hyper-stigmergic-morphogenesisII/tasks/session-integration-recovery-01a134ae/human-authority/original-reviewed-proposal');out=Path('/Users/cno/hyper-stigmergic-morphogenesisII/tasks/session-integration-recovery-01a134ae/human-inventory');fixture=out/'fixture';fixture.mkdir(parents=True,exist_ok=True)
for f in ['scripts/company-os-mutation-auth-inventory.mjs','scripts/company-os-mutation-auth-inventory.test.mjs','config/company-os-mutation-auth-classifications.json','crates/company-os-api/src/http.rs','src/console/mod.rs']:
 dst=fixture/f;dst.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(root/f,dst)
for f in ['src/company_os','migrations']:shutil.copytree(root/f,fixture/f,dirs_exist_ok=True)
shutil.copyfile(proposal/'authority.rs',fixture/'src/company_os/tool_call_approvals/authority.rs')
sql=next(proposal.glob('*__human_decider_authority_lock.sql'));shutil.copyfile(sql,fixture/'migrations/20261013020300__human_decider_authority_lock.sql')
owned=['scripts/company-os-mutation-auth-inventory.mjs','scripts/company-os-mutation-auth-inventory.test.mjs','config/company-os-mutation-auth-classifications.json']
(out/'frozen-input-pins.json').write_text(json.dumps({f:hashlib.sha256((root/f).read_bytes()).hexdigest() for f in owned},indent=2)+'\n')
test=fixture/owned[1];s=test.read_text();a=s.index("test('human approval admission requires the live device-authorized share-locked membership'");b=s.index("test('world grant child",a)
s=s[:a]+'''test('protected human authority preserves the existing public inventory boundary', () => {
  const result = runInventory()
  assert.equal(result.status, 0, result.stderr || result.stdout)
  assert.equal(JSON.parse(result.stdout).summary.classification_errors, 0)
})

for (const [name, before, after] of [
  ['token lock', 'FOR SHARE OF token,membership,identity,device_authorization,device', 'FOR SHARE OF membership,identity,device_authorization,device'],
  ['membership lock', 'FOR SHARE OF token,membership,identity,device_authorization,device', 'FOR SHARE OF token,identity,device_authorization,device'],
  ['identity lock', 'FOR SHARE OF token,membership,identity,device_authorization,device', 'FOR SHARE OF token,membership,device_authorization,device'],
  ['authorization lock', 'FOR SHARE OF token,membership,identity,device_authorization,device', 'FOR SHARE OF token,membership,identity,device'],
  ['device lock', 'FOR SHARE OF token,membership,identity,device_authorization,device', 'FOR SHARE OF token,membership,identity,device_authorization'],
  ['device liveness', "AND device.status='active'", 'AND true'],
  ['tenant assertion', 'PERFORM public.company_authority_assert_tenant(p_company_id);', 'PERFORM 1;'],
  ['actor binding', 'AND token.principal=p_actor', 'AND true'],
  ['authorization version', 'AND token.authorization_version=membership.authorization_version', 'AND true'],
  ['explicit revocation', "AND token.revoked_at IS NULL", ''],
  ['expiry mode', 'NOT p_require_unexpired_token OR token.expires_at IS NULL OR token.expires_at>clock_timestamp()', 'TRUE'],
  ['definer boundary', 'LANGUAGE plpgsql VOLATILE SECURITY DEFINER', 'LANGUAGE plpgsql VOLATILE SECURITY INVOKER'],
  ['safe search path', 'SET search_path = pg_catalog, public', 'SET search_path = public, attacker'],
  ['PUBLIC revoke', 'REVOKE ALL ON FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) FROM PUBLIC;', ''],
  ['runtime EXECUTE', 'TO hsm_company_runtime;', 'TO hsm_company_readonly;'],
]) {
  test(`protected human authority cannot lose its ${name}`, () => {
    withFixture(({ fixture, patch }) => {
      patch('migrations/20261013020300__human_decider_authority_lock.sql', source => source.replace(before, after))
      assertGateRejects(fixture, 'human-membership-approval')
    })
  })
}

test('protected human authority rejects a later PUBLIC execution grant', () => {
  withFixture(({ fixture }) => {
    writeFileSync(join(fixture, 'migrations/99999999999999__public_human_authority.sql'),
      'GRANT EXECUTE ON FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) TO PUBLIC;\\n')
    assertGateRejects(fixture, 'human-membership-approval')
  })
})

test('protected human authority cannot discard the caller expiry argument', () => {
  withFixture(({ fixture, patch }) => {
    patch('src/company_os/tool_call_approvals/authority.rs', source =>
      source.replace('.bind(require_unexpired_token)', '.bind(false)'))
    assertGateRejects(fixture, 'human-membership-approval')
  })
})

test('protected standing authority must preserve its expiry policy and human-owner role filter', () => {
  withFixture(({ fixture, patch }) => {
    patch('src/company_os/tool_call_approvals/authority.rs', source =>
      source.replace('human_decider_authority_tx(tx, company_id, actor, governance, false)',
        'human_decider_authority_tx(tx, company_id, actor, governance, true)'))
    assertGateRejects(fixture, 'human-membership-approval')
  })
})

'''+s[b:];test.write_text(s)
print(out)
