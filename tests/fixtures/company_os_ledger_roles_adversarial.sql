\set ON_ERROR_STOP on

INSERT INTO companies(id, slug, display_name)
VALUES
    ('91000000-0000-0000-0000-000000000001', 'role-proof-a', 'Role proof A'),
    ('91000000-0000-0000-0000-000000000002', 'role-proof-b', 'Role proof B');

INSERT INTO tasks(id, company_id, display_number, title, state)
VALUES
    ('92000000-0000-0000-0000-000000000001', '91000000-0000-0000-0000-000000000001', 1, 'terminal A', 'open'),
    ('92000000-0000-0000-0000-000000000002', '91000000-0000-0000-0000-000000000002', 1, 'terminal B', 'open'),
    ('92000000-0000-0000-0000-000000000003', '91000000-0000-0000-0000-000000000002', 2, 'break-glass B', 'open');

UPDATE tasks
SET state = 'done'
WHERE id = '92000000-0000-0000-0000-000000000001';

WITH receipt AS (
    INSERT INTO governance_events(
        id,company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (
        '93000000-0000-0000-0000-000000000001',
        '91000000-0000-0000-0000-000000000002','fixture',
        'authored_bead_outbox_prepared','bead','role-proof-b',
        '{"schema":"company_os.bead_outbox.v1"}','info','system'
    ) RETURNING id
)
INSERT INTO company_bead_outbox_operations(
    id,company_id,bead_id,task_id,operation,idempotency_key,
    request_hash,receipt_id,created_by
) SELECT '94000000-0000-0000-0000-000000000001',
    '91000000-0000-0000-0000-000000000002','role-proof-b',
    '92000000-0000-0000-0000-000000000002','claim','role-proof-execute',
    repeat('a',64),receipt.id,'fixture' FROM receipt;

-- Exact owner/run/link evidence for the real-LOGIN positive break-glass lane.
-- The privileged-role trigger permits bootstrap only through the table owner
-- (the migration-owned setup lane). Exercise that lane explicitly instead of
-- having the superuser connection bypass the contract as `cno`.
SET ROLE hsm_company_migration_owner;
INSERT INTO company_agents(id,company_id,name,role,title,status)
VALUES ('95000000-0000-0000-0000-000000000001',
        '91000000-0000-0000-0000-000000000002','role-owner','owner','Owner','active');
RESET ROLE;
INSERT INTO company_principal_tokens(
    id,company_id,principal,token_hash,created_by,principal_kind,principal_id
) VALUES (
    '96000000-0000-0000-0000-000000000001',
    '91000000-0000-0000-0000-000000000002','role-owner',
    encode(sha256(convert_to('role-proof-owner-token','UTF8')),'hex'),
    'fixture','company_agent','95000000-0000-0000-0000-000000000001'
);
-- Current mutation admission requires an explicit scoped delegation when the
-- company policy enforces delegation. Seed the owner self-delegation through
-- the migration-owned setup lane so the HTTP proof exercises the real
-- verified-identity + delegation path rather than an unscoped compatibility
-- bypass.
SET ROLE hsm_company_migration_owner;
INSERT INTO company_delegations(
    id,company_id,grantor,grantee,action_scope,status,expires_at,
    grantor_kind,grantor_id,grantee_kind,grantee_id
) VALUES (
    '99000000-0000-0000-0000-000000000001',
    '91000000-0000-0000-0000-000000000002',
    'role-owner','role-owner','company_os:tasks','active',now()+interval '1 hour',
    'company_agent','95000000-0000-0000-0000-000000000001',
    'company_agent','95000000-0000-0000-0000-000000000001'
);
RESET ROLE;
INSERT INTO agent_runs(id,company_id,task_id,status,external_system)
VALUES ('97000000-0000-0000-0000-000000000001',
        '91000000-0000-0000-0000-000000000002',
        '92000000-0000-0000-0000-000000000003','settlement_pending','fixture');
INSERT INTO agent_runs(id,company_id,task_id,status,external_system,summary)
VALUES ('97000000-0000-0000-0000-000000000002',
        '91000000-0000-0000-0000-000000000002',
        '92000000-0000-0000-0000-000000000002','error','fixture','connection timed out');
INSERT INTO agent_runs(id,company_id,status,external_system)
VALUES ('97000000-0000-0000-0000-000000000003',
        '91000000-0000-0000-0000-000000000002','running','fixture');
INSERT INTO governance_events(
    id,company_id,actor,action,subject_type,subject_id,payload,severity,origin
) VALUES (
    '93000000-0000-0000-0000-000000000002',
    '91000000-0000-0000-0000-000000000002','role-owner','authored_bead_link',
    'bead','role-proof-break-glass',jsonb_build_object(
        'schema','company_os.bead_link.v1','bead_id','role-proof-break-glass',
        'task_id','92000000-0000-0000-0000-000000000003'::uuid,
        'provenance','fixture'),'info','system'
),(
    '93000000-0000-0000-0000-000000000003',
    '91000000-0000-0000-0000-000000000002','role-owner','authored_bead_completion',
    'bead','role-proof-break-glass',jsonb_build_object(
        'schema','company_os.bead_completion.v1','bead_id','role-proof-break-glass',
        'task_id','92000000-0000-0000-0000-000000000003'::uuid,
        'run_id','97000000-0000-0000-0000-000000000001'::uuid,
        'outcome','success'),'info','system'
);
INSERT INTO bead_task_correlations(
    id,company_id,bead_id,task_id,receipt_id,phase,provenance,created_by
) VALUES (
    '98000000-0000-0000-0000-000000000001',
    '91000000-0000-0000-0000-000000000002','role-proof-break-glass',
    '92000000-0000-0000-0000-000000000003',
    '93000000-0000-0000-0000-000000000002','linked','fixture','role-owner'
);
INSERT INTO bead_task_correlations(
    id,company_id,bead_id,task_id,run_id,receipt_id,phase,outcome,provenance,created_by
) VALUES (
    '98000000-0000-0000-0000-000000000002',
    '91000000-0000-0000-0000-000000000002','role-proof-break-glass',
    '92000000-0000-0000-0000-000000000003',
    '97000000-0000-0000-0000-000000000001',
    '93000000-0000-0000-0000-000000000003','completed','success','run_completion','role-owner'
);
UPDATE tasks SET state='close_pending',
                 terminal_run_id='97000000-0000-0000-0000-000000000001'
WHERE id='92000000-0000-0000-0000-000000000003';

DO $$
DECLARE
    proof RECORD;
BEGIN
    SELECT * INTO proof
      FROM company_verify_terminal_receipt_chain('91000000-0000-0000-0000-000000000001');
    IF NOT proof.valid OR proof.checked_count <> 1 THEN
        RAISE EXCEPTION 'terminal receipt chain was not created: %', row_to_json(proof);
    END IF;
END $$;

DO $$
BEGIN
    IF has_table_privilege('hsm_company_runtime', 'company_terminal_receipts', 'INSERT')
       OR has_table_privilege('hsm_company_runtime', 'company_task_terminal_break_glass', 'INSERT')
       OR has_table_privilege('hsm_company_readonly', 'tasks', 'UPDATE')
       OR has_table_privilege('hsm_company_executor', 'tasks', 'INSERT')
       OR has_table_privilege('hsm_company_executor', 'company_bead_outbox_operations', 'UPDATE')
       OR has_table_privilege('hsm_company_reconciler', 'bead_task_correlations', 'INSERT')
       OR NOT has_function_privilege('hsm_company_executor', 'company_executor_begin_outbox(uuid,uuid,text,text,text)', 'EXECUTE')
       OR NOT has_function_privilege('hsm_company_reconciler', 'company_reconciler_break_glass(uuid,uuid,text,uuid,text,text,text,text)', 'EXECUTE')
       OR NOT has_table_privilege('hsm_company_readonly', 'company_terminal_receipts', 'SELECT') THEN
        RAISE EXCEPTION 'database role matrix does not match the declared authority contract';
    END IF;
    -- The VCS ledger has a deliberate read-only runtime lane (migration
    -- 20260731190000).  The boundary is crossed only if Company OS takes
    -- ownership or receives mutation privileges; SELECT is not a violation.
    IF to_regclass('public.company_vcs_workspace_intents') IS NOT NULL
       AND (
           (SELECT tableowner = 'hsm_company_migration_owner'
              FROM pg_tables
             WHERE schemaname = 'public' AND tablename = 'company_vcs_workspace_intents')
           OR has_table_privilege('hsm_company_runtime', 'company_vcs_workspace_intents', 'INSERT')
           OR has_table_privilege('hsm_company_runtime', 'company_vcs_workspace_intents', 'UPDATE')
           OR has_table_privilege('hsm_company_runtime', 'company_vcs_workspace_intents', 'DELETE')
           OR has_table_privilege('hsm_company_readonly', 'company_vcs_workspace_intents', 'INSERT')
           OR has_table_privilege('hsm_company_readonly', 'company_vcs_workspace_intents', 'UPDATE')
           OR has_table_privilege('hsm_company_readonly', 'company_vcs_workspace_intents', 'DELETE')
       ) THEN
        RAISE EXCEPTION 'Company OS role migration crossed the dedicated VCS ledger boundary';
    END IF;
END $$;

-- The runtime can drive a valid task transition through protected triggers but
-- cannot disable those triggers or fabricate/update/delete canonical receipts.
SET ROLE hsm_company_runtime;
DO $$
BEGIN
    BEGIN
        EXECUTE 'ALTER TABLE tasks DISABLE TRIGGER company_tasks_append_terminal_receipt';
        RAISE EXCEPTION 'runtime unexpectedly disabled terminal receipt trigger';
    EXCEPTION WHEN insufficient_privilege THEN
        NULL;
    END;
    BEGIN
        INSERT INTO company_terminal_receipts(
            company_id, sequence, task_id, terminal_generation, terminal_state,
            receipt_kind, previous_hash, receipt_hash, payload
        ) VALUES (
            '91000000-0000-0000-0000-000000000001', 99,
            '92000000-0000-0000-0000-000000000001', 0, 'done',
            'terminal_settled', repeat('0',64), repeat('1',64), '{}'::jsonb
        );
        RAISE EXCEPTION 'runtime unexpectedly fabricated terminal receipt';
    EXCEPTION WHEN insufficient_privilege THEN
        NULL;
    END;
    BEGIN
        UPDATE company_terminal_receipts SET payload = '{}'::jsonb;
        RAISE EXCEPTION 'runtime unexpectedly rewrote terminal receipt';
    EXCEPTION WHEN insufficient_privilege THEN
        NULL;
    END;
    BEGIN
        DELETE FROM company_terminal_receipts;
        RAISE EXCEPTION 'runtime unexpectedly deleted terminal receipt';
    EXCEPTION WHEN insufficient_privilege THEN
        NULL;
    END;
END $$;
RESET ROLE;

-- Composite tenant foreign keys refuse a receipt that binds company A to
-- company B's task even when tested through the migration-owner recovery lane.
SET ROLE hsm_company_migration_owner;
DO $$
BEGIN
    BEGIN
        INSERT INTO company_terminal_receipts(
            company_id, sequence, task_id, terminal_generation, terminal_state,
            receipt_kind, previous_hash, receipt_hash, payload
        ) VALUES (
            '91000000-0000-0000-0000-000000000001', 2,
            '92000000-0000-0000-0000-000000000002', 0, 'done',
            'terminal_settled', repeat('0',64), repeat('1',64), '{}'::jsonb
        );
        RAISE EXCEPTION 'cross-tenant receipt unexpectedly succeeded';
    EXCEPTION WHEN foreign_key_violation THEN
        NULL;
    END;
END $$;
RESET ROLE;
