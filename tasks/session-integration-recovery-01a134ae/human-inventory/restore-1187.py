from pathlib import Path
r=Path('/Users/cno/hyper-stigmergic-morphogenesisII/tasks/session-integration-recovery-01a134ae/human-inventory/fixture/scripts');p=r/'company-os-mutation-auth-inventory.mjs';s=p.read_text();old="      privileges.set(role.trim().replace(/^\"|\"$/g, '').toLowerCase(), match[1].toUpperCase() === 'GRANT')";new="      const text = role.trim()\n      const name = text.startsWith('\"') ? text.slice(1, -1) : text.toLowerCase()\n      privileges.set(name === 'public' && text.startsWith('\"') ? 'quoted:public' : name,\n        match[1].toUpperCase() === 'GRANT')";assert old in s;s=s.replace(old,new,1)
s=s.replace('OWNER\\s+TO\\s+([A-Za-z_][A-Za-z0-9_]*);','OWNER\\s+TO\\s+([^;]+);',1)
s=s.replace("owners.at(-1)[1] === 'hsm_company_migration_owner'", "owners.at(-1)[1].trim().replace(/^\"|\"$/g, '') === 'hsm_company_migration_owner'",1);p.write_text(s)
p=r/'company-os-mutation-auth-inventory.test.mjs';s=p.read_text();s+='''

test('protected human authority cannot hide runtime ownership behind a quoted role', () => {
  withFixture(({ fixture }) => {
    writeFileSync(join(fixture, 'migrations/99999999999999__quoted_runtime_human_owner.sql'),
      'ALTER FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) OWNER TO "hsm_company_runtime";\\n')
    assertGateRejects(fixture, 'human-membership-approval')
  })
})
''';p.write_text(s)
