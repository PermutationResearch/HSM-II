-- Tenant-safe graph edges, recoverable trace rerun claims, and replay-safe
-- outbound OpenAPI mutations. This installation stage deliberately does not
-- validate legacy graph rows: it must commit the NOT VALID protections and
-- audit surfaces even when historical rows need operator remediation. The next
-- migration is the separate, transactional validation gate.

CREATE UNIQUE INDEX IF NOT EXISTS uq_tasks_company_id_id ON tasks(company_id,id);

-- IF NOT EXISTS is name-based. Refuse a drifted same-named index instead of
-- allowing it to masquerade as the composite tenant key required by the FKs.
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM pg_class index_relation
        JOIN pg_index index_definition ON index_definition.indexrelid=index_relation.oid
        JOIN pg_am access_method ON access_method.oid=index_relation.relam
        WHERE index_relation.relnamespace=(
                  SELECT relnamespace FROM pg_class WHERE oid='tasks'::regclass
              )
          AND index_relation.relname='uq_tasks_company_id_id'
          AND index_definition.indrelid='tasks'::regclass
          AND index_definition.indisunique
          AND index_definition.indisvalid
          AND index_definition.indisready
          AND index_definition.indnkeyatts=2
          AND index_definition.indnatts=2
          AND index_definition.indkey[0]=(
              SELECT attnum FROM pg_attribute
              WHERE attrelid='tasks'::regclass AND attname='company_id' AND NOT attisdropped
          )
          AND index_definition.indkey[1]=(
              SELECT attnum FROM pg_attribute
              WHERE attrelid='tasks'::regclass AND attname='id' AND NOT attisdropped
          )
          AND index_definition.indpred IS NULL
          AND index_definition.indexprs IS NULL
          AND access_method.amname='btree'
    ) THEN
        RAISE EXCEPTION 'uq_tasks_company_id_id exists but is not the required unique btree index on tasks(company_id,id)';
    END IF;
END $$;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM pg_constraint constraint_definition
        WHERE constraint_definition.conrelid='task_dependencies'::regclass
          AND constraint_definition.conname='task_dependencies_task_tenant_fk'
          AND NOT (
              constraint_definition.contype='f'
              AND constraint_definition.confrelid='tasks'::regclass
              AND constraint_definition.conkey=ARRAY[
                  (SELECT attnum FROM pg_attribute WHERE attrelid='task_dependencies'::regclass AND attname='company_id' AND NOT attisdropped),
                  (SELECT attnum FROM pg_attribute WHERE attrelid='task_dependencies'::regclass AND attname='task_id' AND NOT attisdropped)
              ]::SMALLINT[]
              AND constraint_definition.confkey=ARRAY[
                  (SELECT attnum FROM pg_attribute WHERE attrelid='tasks'::regclass AND attname='company_id' AND NOT attisdropped),
                  (SELECT attnum FROM pg_attribute WHERE attrelid='tasks'::regclass AND attname='id' AND NOT attisdropped)
              ]::SMALLINT[]
              AND constraint_definition.confdeltype='c'
              AND constraint_definition.confupdtype='a'
              AND constraint_definition.confmatchtype='s'
              AND NOT constraint_definition.condeferrable
              AND NOT constraint_definition.condeferred
          )
    ) THEN
        RAISE EXCEPTION 'task_dependencies_task_tenant_fk exists with an incompatible definition';
    END IF;

    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
        WHERE conrelid='task_dependencies'::regclass
          AND conname='task_dependencies_task_tenant_fk'
    ) THEN
        ALTER TABLE task_dependencies
            ADD CONSTRAINT task_dependencies_task_tenant_fk
            FOREIGN KEY(company_id,task_id)
            REFERENCES tasks(company_id,id) ON DELETE CASCADE NOT VALID;
    END IF;
END $$;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM pg_constraint constraint_definition
        WHERE constraint_definition.conrelid='task_dependencies'::regclass
          AND constraint_definition.conname='task_dependencies_depends_tenant_fk'
          AND NOT (
              constraint_definition.contype='f'
              AND constraint_definition.confrelid='tasks'::regclass
              AND constraint_definition.conkey=ARRAY[
                  (SELECT attnum FROM pg_attribute WHERE attrelid='task_dependencies'::regclass AND attname='company_id' AND NOT attisdropped),
                  (SELECT attnum FROM pg_attribute WHERE attrelid='task_dependencies'::regclass AND attname='depends_on_task_id' AND NOT attisdropped)
              ]::SMALLINT[]
              AND constraint_definition.confkey=ARRAY[
                  (SELECT attnum FROM pg_attribute WHERE attrelid='tasks'::regclass AND attname='company_id' AND NOT attisdropped),
                  (SELECT attnum FROM pg_attribute WHERE attrelid='tasks'::regclass AND attname='id' AND NOT attisdropped)
              ]::SMALLINT[]
              AND constraint_definition.confdeltype='c'
              AND constraint_definition.confupdtype='a'
              AND constraint_definition.confmatchtype='s'
              AND NOT constraint_definition.condeferrable
              AND NOT constraint_definition.condeferred
          )
    ) THEN
        RAISE EXCEPTION 'task_dependencies_depends_tenant_fk exists with an incompatible definition';
    END IF;

    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
        WHERE conrelid='task_dependencies'::regclass
          AND conname='task_dependencies_depends_tenant_fk'
    ) THEN
        ALTER TABLE task_dependencies
            ADD CONSTRAINT task_dependencies_depends_tenant_fk
            FOREIGN KEY(company_id,depends_on_task_id)
            REFERENCES tasks(company_id,id) ON DELETE CASCADE NOT VALID;
    END IF;
END $$;

-- Non-destructive audit surface for legacy rows that prevent validation. New
-- invalid writes are already rejected by the NOT VALID constraints; this view
-- makes the finite legacy remediation queue explicit without rewriting ledger
-- data during migration.
CREATE OR REPLACE VIEW task_dependency_tenant_violations AS
SELECT d.company_id,
       d.task_id,
       task_row.company_id AS task_company_id,
       d.depends_on_task_id,
       dependency_row.company_id AS depends_on_company_id,
       d.created_at
FROM task_dependencies d
LEFT JOIN tasks task_row ON task_row.id=d.task_id
LEFT JOIN tasks dependency_row ON dependency_row.id=d.depends_on_task_id
WHERE task_row.id IS NULL
   OR dependency_row.id IS NULL
   OR task_row.company_id IS DISTINCT FROM d.company_id
   OR dependency_row.company_id IS DISTINCT FROM d.company_id;

COMMENT ON VIEW task_dependency_tenant_violations IS
'Legacy task dependency rows blocking tenant-FK validation. Review and remediate explicitly; this migration never deletes ledger data.';

CREATE OR REPLACE VIEW task_dependency_tenant_integrity_status AS
WITH expected(constraint_name, child_column) AS (
    VALUES ('task_dependencies_task_tenant_fk'::TEXT, 'task_id'::TEXT),
           ('task_dependencies_depends_tenant_fk'::TEXT, 'depends_on_task_id'::TEXT)
)
SELECT expected.constraint_name,
       constraint_definition.oid IS NOT NULL AS definition_compatible,
       COALESCE(constraint_definition.convalidated, false) AS validated,
       (SELECT count(*) FROM task_dependency_tenant_violations) AS violation_count
FROM expected
LEFT JOIN pg_constraint constraint_definition
  ON constraint_definition.conrelid='task_dependencies'::regclass
 AND constraint_definition.conname=expected.constraint_name
 AND constraint_definition.contype='f'
 AND constraint_definition.confrelid='tasks'::regclass
 AND constraint_definition.conkey=ARRAY[
     (SELECT attnum FROM pg_attribute WHERE attrelid='task_dependencies'::regclass AND attname='company_id' AND NOT attisdropped),
     (SELECT attnum FROM pg_attribute WHERE attrelid='task_dependencies'::regclass AND attname=expected.child_column AND NOT attisdropped)
 ]::SMALLINT[]
 AND constraint_definition.confkey=ARRAY[
     (SELECT attnum FROM pg_attribute WHERE attrelid='tasks'::regclass AND attname='company_id' AND NOT attisdropped),
     (SELECT attnum FROM pg_attribute WHERE attrelid='tasks'::regclass AND attname='id' AND NOT attisdropped)
 ]::SMALLINT[]
 AND constraint_definition.confdeltype='c'
 AND constraint_definition.confupdtype='a'
 AND constraint_definition.confmatchtype='s'
 AND NOT constraint_definition.condeferrable
 AND NOT constraint_definition.condeferred;

COMMENT ON VIEW task_dependency_tenant_integrity_status IS
'Tenant-integrity proof: both rows must be definition_compatible=true, validated=true, and violation_count=0 before completion is declared.';

ALTER TABLE trace_skill_promotions
    ADD COLUMN IF NOT EXISTS re_run_claimed_at TIMESTAMPTZ;

UPDATE trace_skill_promotions SET re_run_claimed_at=updated_at
WHERE re_run_task_id IS NOT NULL AND re_run_outcome IS NULL AND re_run_claimed_at IS NULL;

ALTER TABLE company_tool_executions
    ADD COLUMN IF NOT EXISTS idempotency_key TEXT;

CREATE UNIQUE INDEX IF NOT EXISTS uq_openapi_execution_idempotency
    ON company_tool_executions(company_id,tool_key,idempotency_key)
    WHERE idempotency_key IS NOT NULL;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM pg_class index_relation
        JOIN pg_index index_definition ON index_definition.indexrelid=index_relation.oid
        JOIN pg_am access_method ON access_method.oid=index_relation.relam
        WHERE index_relation.relnamespace=(
                  SELECT relnamespace FROM pg_class WHERE oid='company_tool_executions'::regclass
              )
          AND index_relation.relname='uq_openapi_execution_idempotency'
          AND index_definition.indrelid='company_tool_executions'::regclass
          AND index_definition.indisunique
          AND index_definition.indisvalid
          AND index_definition.indisready
          AND index_definition.indnkeyatts=3
          AND index_definition.indnatts=3
          AND index_definition.indkey[0]=(
              SELECT attnum FROM pg_attribute
              WHERE attrelid='company_tool_executions'::regclass AND attname='company_id' AND NOT attisdropped
          )
          AND index_definition.indkey[1]=(
              SELECT attnum FROM pg_attribute
              WHERE attrelid='company_tool_executions'::regclass AND attname='tool_key' AND NOT attisdropped
          )
          AND index_definition.indkey[2]=(
              SELECT attnum FROM pg_attribute
              WHERE attrelid='company_tool_executions'::regclass AND attname='idempotency_key' AND NOT attisdropped
          )
          AND index_definition.indexprs IS NULL
          AND pg_get_expr(index_definition.indpred,index_definition.indrelid)='(idempotency_key IS NOT NULL)'
          AND access_method.amname='btree'
    ) THEN
        RAISE EXCEPTION 'uq_openapi_execution_idempotency exists but is not the required partial unique index';
    END IF;
END $$;
