-- Race-safe task/run event allocation. Parent counters are the serialization point;
-- historical child sequences remain unchanged.

ALTER TABLE tasks
    ADD COLUMN IF NOT EXISTS next_event_seq BIGINT;

ALTER TABLE agent_runs
    ADD COLUMN IF NOT EXISTS next_event_seq BIGINT;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM pg_attribute
        WHERE attrelid = 'tasks'::regclass
          AND attname = 'next_event_seq'
          AND NOT attisdropped
          AND atttypid = 'bigint'::regtype
          AND attidentity = ''
          AND attgenerated = ''
    ) THEN
        RAISE EXCEPTION 'tasks.next_event_seq exists with an incompatible definition';
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_attribute
        WHERE attrelid = 'agent_runs'::regclass
          AND attname = 'next_event_seq'
          AND NOT attisdropped
          AND atttypid = 'bigint'::regtype
          AND attidentity = ''
          AND attgenerated = ''
    ) THEN
        RAISE EXCEPTION 'agent_runs.next_event_seq exists with an incompatible definition';
    END IF;
END
$$;

-- Install rolling-deployment compatibility before deriving historical maxima.
-- Old binaries still allocate from child MAX(...)+1; these triggers move the
-- stable parent counter forward in the same transaction as their child insert.
DO $install_event_sequence_functions$
BEGIN
    IF to_regprocedure('public.sync_task_event_parent_sequence()') IS NULL THEN
        EXECUTE $function_definition$
            CREATE FUNCTION public.sync_task_event_parent_sequence()
            RETURNS trigger
            LANGUAGE plpgsql
            VOLATILE
            SECURITY INVOKER
            SET search_path = pg_catalog, public
            AS $function_body$
            BEGIN
                UPDATE public.tasks
                SET next_event_seq = GREATEST(COALESCE(next_event_seq, 0), NEW.seq)
                WHERE id = NEW.task_id
                  AND company_id = NEW.company_id;
                IF NOT FOUND THEN
                    RAISE EXCEPTION 'task event parent does not match task/company identity'
                        USING ERRCODE = 'foreign_key_violation';
                END IF;
                RETURN NEW;
            END
            $function_body$
        $function_definition$;
    END IF;

    IF to_regprocedure('public.sync_run_event_parent_sequence()') IS NULL THEN
        EXECUTE $function_definition$
            CREATE FUNCTION public.sync_run_event_parent_sequence()
            RETURNS trigger
            LANGUAGE plpgsql
            VOLATILE
            SECURITY INVOKER
            SET search_path = pg_catalog, public
            AS $function_body$
            BEGIN
                UPDATE public.agent_runs
                SET next_event_seq = GREATEST(COALESCE(next_event_seq, 0), NEW.event_seq)
                WHERE id = NEW.run_id
                  AND company_id = NEW.company_id
                  AND task_id IS NOT DISTINCT FROM NEW.task_id;
                IF NOT FOUND THEN
                    RAISE EXCEPTION 'run event parent does not match run/company/task identity'
                        USING ERRCODE = 'foreign_key_violation';
                END IF;
                RETURN NEW;
            END
            $function_body$
        $function_definition$;
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_proc AS function_definition
        JOIN pg_namespace AS function_schema
          ON function_schema.oid = function_definition.pronamespace
        JOIN pg_language AS function_language
          ON function_language.oid = function_definition.prolang
        WHERE function_schema.nspname = 'public'
          AND function_definition.proname = 'sync_task_event_parent_sequence'
          AND function_definition.pronargs = 0
          AND function_definition.prorettype = 'trigger'::regtype
          AND function_language.lanname = 'plpgsql'
          AND function_definition.provolatile = 'v'
          AND NOT function_definition.prosecdef
          AND function_definition.proconfig = ARRAY['search_path=pg_catalog, public']::TEXT[]
          AND function_definition.prosrc = $expected_body$
            BEGIN
                UPDATE public.tasks
                SET next_event_seq = GREATEST(COALESCE(next_event_seq, 0), NEW.seq)
                WHERE id = NEW.task_id
                  AND company_id = NEW.company_id;
                IF NOT FOUND THEN
                    RAISE EXCEPTION 'task event parent does not match task/company identity'
                        USING ERRCODE = 'foreign_key_violation';
                END IF;
                RETURN NEW;
            END
            $expected_body$
    ) THEN
        RAISE EXCEPTION 'public.sync_task_event_parent_sequence() exists with an incompatible definition';
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_proc AS function_definition
        JOIN pg_namespace AS function_schema
          ON function_schema.oid = function_definition.pronamespace
        JOIN pg_language AS function_language
          ON function_language.oid = function_definition.prolang
        WHERE function_schema.nspname = 'public'
          AND function_definition.proname = 'sync_run_event_parent_sequence'
          AND function_definition.pronargs = 0
          AND function_definition.prorettype = 'trigger'::regtype
          AND function_language.lanname = 'plpgsql'
          AND function_definition.provolatile = 'v'
          AND NOT function_definition.prosecdef
          AND function_definition.proconfig = ARRAY['search_path=pg_catalog, public']::TEXT[]
          AND function_definition.prosrc = $expected_body$
            BEGIN
                UPDATE public.agent_runs
                SET next_event_seq = GREATEST(COALESCE(next_event_seq, 0), NEW.event_seq)
                WHERE id = NEW.run_id
                  AND company_id = NEW.company_id
                  AND task_id IS NOT DISTINCT FROM NEW.task_id;
                IF NOT FOUND THEN
                    RAISE EXCEPTION 'run event parent does not match run/company/task identity'
                        USING ERRCODE = 'foreign_key_violation';
                END IF;
                RETURN NEW;
            END
            $expected_body$
    ) THEN
        RAISE EXCEPTION 'public.sync_run_event_parent_sequence() exists with an incompatible definition';
    END IF;
END
$install_event_sequence_functions$;

DO $install_event_sequence_triggers$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM pg_trigger
        WHERE tgrelid = 'public.task_events'::regclass
          AND tgname = 'task_events_sync_parent_sequence_trg'
          AND NOT tgisinternal
    ) THEN
        CREATE TRIGGER task_events_sync_parent_sequence_trg
            AFTER INSERT ON public.task_events
            FOR EACH ROW
            EXECUTE FUNCTION public.sync_task_event_parent_sequence();
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_trigger
        WHERE tgrelid = 'public.run_execution_events'::regclass
          AND tgname = 'run_execution_events_sync_parent_sequence_trg'
          AND NOT tgisinternal
    ) THEN
        CREATE TRIGGER run_execution_events_sync_parent_sequence_trg
            AFTER INSERT ON public.run_execution_events
            FOR EACH ROW
            EXECUTE FUNCTION public.sync_run_event_parent_sequence();
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_trigger
        WHERE tgrelid = 'public.task_events'::regclass
          AND tgname = 'task_events_sync_parent_sequence_trg'
          AND NOT tgisinternal
          AND tgenabled = 'O'
          AND tgtype = 5
          AND tgnargs = 0
          AND tgqual IS NULL
          AND tgfoid = 'public.sync_task_event_parent_sequence()'::regprocedure
    ) THEN
        RAISE EXCEPTION 'task_events_sync_parent_sequence_trg exists with an incompatible definition';
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_trigger
        WHERE tgrelid = 'public.run_execution_events'::regclass
          AND tgname = 'run_execution_events_sync_parent_sequence_trg'
          AND NOT tgisinternal
          AND tgenabled = 'O'
          AND tgtype = 5
          AND tgnargs = 0
          AND tgqual IS NULL
          AND tgfoid = 'public.sync_run_event_parent_sequence()'::regprocedure
    ) THEN
        RAISE EXCEPTION 'run_execution_events_sync_parent_sequence_trg exists with an incompatible definition';
    END IF;
END
$install_event_sequence_triggers$;

UPDATE tasks AS task_parent
SET next_event_seq = GREATEST(
    COALESCE(task_parent.next_event_seq, 0),
    COALESCE((
        SELECT MAX(event.seq)
        FROM task_events AS event
        WHERE event.task_id = task_parent.id
    ), 0)
);

UPDATE agent_runs AS run_parent
SET next_event_seq = GREATEST(
    COALESCE(run_parent.next_event_seq, 0),
    COALESCE((
        SELECT MAX(event.event_seq)
        FROM run_execution_events AS event
        WHERE event.run_id = run_parent.id
    ), 0)
);

ALTER TABLE tasks
    ALTER COLUMN next_event_seq SET DEFAULT 0,
    ALTER COLUMN next_event_seq SET NOT NULL;

ALTER TABLE agent_runs
    ALTER COLUMN next_event_seq SET DEFAULT 0,
    ALTER COLUMN next_event_seq SET NOT NULL;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM pg_constraint
        WHERE conrelid = 'tasks'::regclass
          AND conname = 'tasks_next_event_seq_nonnegative_chk'
    ) THEN
        ALTER TABLE tasks
            ADD CONSTRAINT tasks_next_event_seq_nonnegative_chk
            CHECK (next_event_seq >= 0);
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_constraint
        WHERE conrelid = 'agent_runs'::regclass
          AND conname = 'agent_runs_next_event_seq_nonnegative_chk'
    ) THEN
        ALTER TABLE agent_runs
            ADD CONSTRAINT agent_runs_next_event_seq_nonnegative_chk
            CHECK (next_event_seq >= 0);
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_constraint
        WHERE conrelid = 'tasks'::regclass
          AND conname = 'tasks_next_event_seq_nonnegative_chk'
          AND contype = 'c'
          AND convalidated
          AND NOT condeferrable
          AND pg_get_constraintdef(oid, false) = 'CHECK ((next_event_seq >= 0))'
    ) THEN
        RAISE EXCEPTION 'tasks_next_event_seq_nonnegative_chk exists with an incompatible definition';
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_constraint
        WHERE conrelid = 'agent_runs'::regclass
          AND conname = 'agent_runs_next_event_seq_nonnegative_chk'
          AND contype = 'c'
          AND convalidated
          AND NOT condeferrable
          AND pg_get_constraintdef(oid, false) = 'CHECK ((next_event_seq >= 0))'
    ) THEN
        RAISE EXCEPTION 'agent_runs_next_event_seq_nonnegative_chk exists with an incompatible definition';
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_attribute AS attribute_definition
        JOIN pg_attrdef AS default_definition
          ON default_definition.adrelid = attribute_definition.attrelid
         AND default_definition.adnum = attribute_definition.attnum
        WHERE attribute_definition.attrelid = 'tasks'::regclass
          AND attribute_definition.attname = 'next_event_seq'
          AND NOT attribute_definition.attisdropped
          AND attribute_definition.atttypid = 'bigint'::regtype
          AND attribute_definition.attnotnull
          AND pg_get_expr(default_definition.adbin, default_definition.adrelid) = '0'
    ) THEN
        RAISE EXCEPTION 'tasks.next_event_seq final definition is incompatible';
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_attribute AS attribute_definition
        JOIN pg_attrdef AS default_definition
          ON default_definition.adrelid = attribute_definition.attrelid
         AND default_definition.adnum = attribute_definition.attnum
        WHERE attribute_definition.attrelid = 'agent_runs'::regclass
          AND attribute_definition.attname = 'next_event_seq'
          AND NOT attribute_definition.attisdropped
          AND attribute_definition.atttypid = 'bigint'::regtype
          AND attribute_definition.attnotnull
          AND pg_get_expr(default_definition.adbin, default_definition.adrelid) = '0'
    ) THEN
        RAISE EXCEPTION 'agent_runs.next_event_seq final definition is incompatible';
    END IF;
END
$$;
