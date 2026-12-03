from pathlib import Path
p=Path('/Users/cno/hyper-stigmergic-morphogenesisII/tasks/session-integration-recovery-01a134ae/human-inventory/fixture/scripts/company-os-mutation-auth-inventory.test.mjs');s=p.read_text();s+='''

test('protected human authority cannot borrow a comment-only active approval helper', () => {
  withFixture(({ fixture, patch }) => {
    patch('src/company_os/http_ops.rs', source => {
      const start = source.indexOf('pub(crate) async fn require_human_approval_principal_tx(')
      const end = source.indexOf('fn mutation_path_is_membership_self_service(', start)
      const changed = source.slice(start, end)
        .replace('super::tool_call_approvals::active_human_decider_authority_tx(', 'unverified_human_authority_tx(')
        .replace('    Ok((actor, governance))', '    // active_human_decider_authority_tx(\\n    Ok((actor, governance))')
      return source.slice(0, start) + changed + source.slice(end)
    })
    assertGateRejects(fixture, 'human-membership-approval')
  })
})

test('protected standing authority cannot borrow a comment-only owner filter', () => {
  withFixture(({ fixture, patch }) => {
    patch('src/company_os/tool_call_approvals/authority.rs', source => source.replace(
      'super::super::agent_oversight::role_is_owner_or_admin(&authority.role)',
      'true /* role_is_owner_or_admin(&authority.role) */'))
    assertGateRejects(fixture, 'human-membership-approval')
  })
})
''';p.write_text(s)
