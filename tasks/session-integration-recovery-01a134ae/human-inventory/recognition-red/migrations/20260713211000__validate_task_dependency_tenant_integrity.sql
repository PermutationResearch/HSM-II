-- Separate proof gate for the tenant-aware task dependency FKs installed by
-- 20260713210000. Keeping validation in its own SQLx transaction preserves the
-- durable audit surface when historical rows violate the new invariant.

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM pg_constraint constraint_definition
        WHERE constraint_definition.conrelid='task_dependencies'::regclass
          AND constraint_definition.conname='task_dependencies_task_tenant_fk'
          AND constraint_definition.contype='f'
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
    ) THEN
        RAISE EXCEPTION 'task_dependencies_task_tenant_fk is missing or incompatible; refusing validation';
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_constraint constraint_definition
        WHERE constraint_definition.conrelid='task_dependencies'::regclass
          AND constraint_definition.conname='task_dependencies_depends_tenant_fk'
          AND constraint_definition.contype='f'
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
    ) THEN
        RAISE EXCEPTION 'task_dependencies_depends_tenant_fk is missing or incompatible; refusing validation';
    END IF;
END $$;

ALTER TABLE task_dependencies
    VALIDATE CONSTRAINT task_dependencies_task_tenant_fk;
ALTER TABLE task_dependencies
    VALIDATE CONSTRAINT task_dependencies_depends_tenant_fk;
