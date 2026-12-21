import assert from 'node:assert/strict';

const literal = value => value === null ? 'NULL' : "'" + String(value).replaceAll("'", "''") + "'";
const lastJson = output => JSON.parse(output.trim().split('\n').filter(Boolean).at(-1));
const signature = 'public.company_human_decider_authority_lock(uuid,uuid,text,boolean)';
const roles = {
  HSM_COMPANY_OS_DATABASE_URL: true,
  HSM_COMPANY_OS_MIGRATION_DATABASE_URL: true,
  HSM_COMPANY_OS_EXECUTOR_DATABASE_URL: false,
  HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL: false,
  HSM_COMPANY_OS_READ_ONLY_DATABASE_URL: false,
};

// Database API probes use only the genuine owner/device/token already created
// by the public fixture. No new grants, owner identities or approvals are minted.
export function verifyAuthoritySql({ sql, sqlLane, sqlTransaction, companyId, otherCompanyId, oneShot, record = () => {} }) {
  assert.equal(typeof sqlTransaction, 'function', 'owned generated fixture transaction seam is required');
  const company = literal(companyId);
  const stateQuery = `BEGIN; SELECT company_set_tenant_context(${company});
    SELECT json_build_object('token_id',t.id,'actor',t.principal,'expires_at',t.expires_at,
      'revoked_at',t.revoked_at,'token_status',t.status,'membership_id',m.id,
      'membership_version',m.authorization_version,'membership_status',m.status,
      'role',m.role,'identity_id',h.id,'identity_status',h.status,
      'authorization_id',a.id,'authorization_status',a.status,'authorization_revoked_at',a.revoked_at,
      'authorization_expires_at',a.expires_at,
      'device_id',d.id,'device_status',d.status,
      'projection',json_build_object('token',to_jsonb(t)-'token_hash',
        'membership',to_jsonb(m),'identity',to_jsonb(h),
        'authorization',to_jsonb(a),'device',to_jsonb(d)))
      FROM governance_events g JOIN company_principal_tokens t
        ON t.id=(g.payload#>>'{governance,principal_token_id}')::uuid AND t.company_id=g.company_id
      JOIN company_human_memberships m ON m.id=t.principal_id AND m.company_id=t.company_id
      JOIN human_identities h ON h.id=m.human_identity_id
      JOIN company_device_authorizations a ON a.id=t.device_authorization_id AND a.company_id=t.company_id
      JOIN human_devices d ON d.id=a.device_id
      WHERE g.company_id=${company} AND g.action='native_action_grant_issued'
        AND g.payload->>'approval_request_id'=${literal(oneShot.approval_request_id)}
      ORDER BY g.created_at DESC,g.id DESC LIMIT 1; COMMIT;`;
  const state = lastJson(sql(stateQuery));
  assert.equal(state.role, 'owner', 'probes require the genuine deciding owner');
  const catalog = lastJson(sql(`SELECT json_build_object('security_definer',p.prosecdef,
    'volatility',p.provolatile,'settings',p.proconfig,'owner',r.rolname,
    'public_execute',EXISTS(SELECT 1 FROM aclexplode(COALESCE(p.proacl,acldefault('f',p.proowner))) a
      WHERE a.grantee=0 AND a.privilege_type='EXECUTE'))
    FROM pg_proc p JOIN pg_roles r ON r.oid=p.proowner WHERE p.oid=${literal(signature)}::regprocedure;`));
  assert.equal(catalog.security_definer, true); assert.equal(catalog.volatility, 'v');
  assert.equal(catalog.owner, 'hsm_company_migration_owner');
  assert.deepEqual(catalog.settings, ['search_path=pg_catalog, public']);
  assert.equal(catalog.public_execute, false);
  const lookup = (requireExpiry = true, actor = state.actor, target = companyId) =>
    `SELECT coalesce(json_agg(x),'[]'::json) FROM ${signature.split('(')[0]}(${literal(target)},${literal(state.token_id)},${literal(actor)},${requireExpiry}) x;`;
  const run = (lane, statement) => sqlLane(lane,
    `BEGIN; SELECT company_set_tenant_context(${company}); ${statement} ROLLBACK;`);
  const success = (lane, statement) => {
    const result = run(lane, statement);
    assert.equal(result.status, 0, `${lane} database API must succeed: ${result.output}`);
    return lastJson(result.output);
  };
  const denied = (lane, statement) => {
    const result = run(lane, statement);
    assert.notEqual(result.status, 0, `${lane} protected operation must refuse`);
    assert.match(result.output, /42501:/, 'denial must be insufficient_privilege, not unrelated SQL failure');
  };
  const lanes = [];
  for (const [lane, expected] of Object.entries(roles)) {
    assert.equal(success(lane, `SELECT to_json(has_function_privilege(current_user,${literal(signature)},'EXECUTE'));`), expected);
    if (expected) assert.equal(success(lane, lookup()).length, 1);
    else denied(lane, lookup());
    lanes.push({ lane, execute: expected, actual_call: expected ? 'allowed' : '42501' });
  }
  const runtime = 'HSM_COMPANY_OS_DATABASE_URL';
  const live = success(runtime, lookup());
  assert.deepEqual(live, [{ membership_id: state.membership_id, human_identity_id: state.identity_id, role: 'owner' }]);
  assert.deepEqual(success(runtime, lookup(true, state.actor + ':forged')), []);
  denied(runtime, lookup(true, state.actor, otherCompanyId));
  const cases = [
    ['natural credential expiry', 'company_principal_tokens', state.token_id, 'expires_at', "clock_timestamp()-interval '1 second'", state.expires_at, true],
    ['explicit credential revocation', 'company_principal_tokens', state.token_id, 'revoked_at', 'clock_timestamp()', state.revoked_at],
    ['inactive token', 'company_principal_tokens', state.token_id, 'status', "'revoked'", state.token_status],
    ['stale membership version', 'company_human_memberships', state.membership_id, 'authorization_version', 'authorization_version+1', state.membership_version],
    ['inactive membership', 'company_human_memberships', state.membership_id, 'status', "'suspended'", state.membership_status],
    ['inactive identity', 'human_identities', state.identity_id, 'status', "'suspended'", state.identity_status],
    ['inactive device authorization', 'company_device_authorizations', state.authorization_id, 'status', "'revoked'", state.authorization_status],
    ['expired device authorization', 'company_device_authorizations', state.authorization_id, 'expires_at', "clock_timestamp()-interval '1 second'", state.authorization_expires_at],
    ['inactive device', 'human_devices', state.device_id, 'status', "'revoked'", state.device_status],
  ];
  const liveness = [];
  record({ catalog, five_role_execute: lanes, liveness });
  for (const [name, table, id, column, replacement, , expiryOnly] of cases) {
    // Revocation is terminal and triggers can append dependent authority events.
    // Observe the lookup in the mutation transaction, then roll every effect
    // back; never try to reopen a committed terminal credential projection.
    const revocation = table === 'company_device_authorizations' && column === 'status'
      ? ',revoked_at=clock_timestamp()' : '';
    const call = requireExpiry => `${signature.split('(')[0]}(${company},${literal(state.token_id)},${literal(state.actor)},${requireExpiry})`;
    try {
      const observed = lastJson(sqlTransaction(`BEGIN;
        SET LOCAL ROLE hsm_company_migration_owner;
        SELECT company_set_tenant_context(${company});
        UPDATE ${table} SET ${column}=${replacement}${revocation} WHERE id=${literal(id)};
        SET LOCAL ROLE hsm_company_runtime;
        SELECT json_build_object('current_user',current_user,'session_user',session_user,
          'active',COALESCE((SELECT json_agg(x) FROM ${call(true)} x),'[]'::json),
          'standing',COALESCE((SELECT json_agg(x) FROM ${call(false)} x),'[]'::json));
        ROLLBACK;`));
      assert.equal(observed.current_user, 'hsm_company_runtime', `${name} must query as the runtime capability`);
      assert.equal(observed.session_user, 'integration_admin', `${name} must use only the owned fixture session`);
      assert.deepEqual(observed.active, [], `${name} must refuse active approval authority`);
      if (expiryOnly) assert.deepEqual(observed.standing, live, 'standing grants bypass only natural token expiry');
      else assert.deepEqual(observed.standing, [], `${name} must still refuse standing grant authority`);
      assert.deepEqual(lastJson(sql(stateQuery)).projection, state.projection,
        `${name} rollback must preserve the exact original non-secret five-table authority projection`);
      assert.deepEqual(success(runtime, lookup()), live, `${name} rollback must preserve actual runtime authority`);
      liveness.push({ case: name, active_refused: true, standing_allowed: Boolean(expiryOnly),
        current_user: observed.current_user, session_user: observed.session_user,
        mutation_rolled_back: true, exact_authority_projection_preserved: true });
      record({ catalog, five_role_execute: lanes, liveness });
    } catch (error) {
      record({ catalog, five_role_execute: lanes, liveness, failed_case: name, error: error.message });
      throw error;
    }
  }
  for (const lane of Object.keys(roles).filter(lane => lane !== 'HSM_COMPANY_OS_MIGRATION_DATABASE_URL')) {
    denied(lane, 'SELECT token_hash FROM company_principal_tokens LIMIT 1;');
  }
  for (const table of ['company_principal_tokens', 'company_human_memberships', 'human_identities', 'company_device_authorizations', 'human_devices']) {
    denied(runtime, `UPDATE ${table} SET status=status WHERE false;`);
  }
  return { catalog, five_role_execute: lanes, live_owner_binding: true,
    wrong_actor_refused: true, cross_tenant_refused: true, liveness,
    direct_runtime_authority_writes_denied: true, service_bearer_hash_reads_denied: true,
    all_probe_authority_columns_restored: true, role_grants_changed: false };
}
