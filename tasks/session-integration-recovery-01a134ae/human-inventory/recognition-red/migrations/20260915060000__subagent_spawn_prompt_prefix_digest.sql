-- Prompt-prefix contract on the subagent spawn ledger (bead
-- hsm-runtime-parity-sagent-5pxt.8).
--
-- Every spawn records the sha256 of the byte-exact prompt prefix (system
-- prompt + tool definitions) the child runs under, and whether that prefix
-- is the parent's ("hot": the parent's provider cache serves the child) or
-- the child's own ("cold"). Both are spawn identity: frozen with the rest of
-- the row by the identity guard, which is re-declared here with the two new
-- columns added to its immutable set.
ALTER TABLE public.company_os_subagent_spawns
    ADD COLUMN prompt_prefix_digest TEXT
        CHECK(prompt_prefix_digest IS NULL OR prompt_prefix_digest ~ '^sha256:[0-9a-f]{64}$'),
    ADD COLUMN prompt_prefix_mode TEXT
        CHECK(prompt_prefix_mode IS NULL OR prompt_prefix_mode IN ('hot','cold'));

CREATE OR REPLACE FUNCTION public.company_os_subagent_spawn_identity_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'subagent spawn ledger rows are append-only'
            USING ERRCODE = '42501';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.parent_run_id IS DISTINCT FROM OLD.parent_run_id
       OR NEW.parent_task_id IS DISTINCT FROM OLD.parent_task_id
       OR NEW.root_run_id IS DISTINCT FROM OLD.root_run_id
       OR NEW.spawn_depth IS DISTINCT FROM OLD.spawn_depth
       OR NEW.role IS DISTINCT FROM OLD.role
       OR NEW.directive IS DISTINCT FROM OLD.directive
       OR NEW.spawn_key IS DISTINCT FROM OLD.spawn_key
       OR NEW.actor IS DISTINCT FROM OLD.actor
       OR NEW.child_task_id IS DISTINCT FROM OLD.child_task_id
       OR NEW.created_at IS DISTINCT FROM OLD.created_at
       OR NEW.approval_event_id IS DISTINCT FROM OLD.approval_event_id
       OR NEW.prompt_prefix_digest IS DISTINCT FROM OLD.prompt_prefix_digest
       OR NEW.prompt_prefix_mode IS DISTINCT FROM OLD.prompt_prefix_mode THEN
        RAISE EXCEPTION 'subagent spawn identity is immutable'
            USING ERRCODE = '42501';
    END IF;
    IF OLD.child_run_id IS NOT NULL
       AND NEW.child_run_id IS DISTINCT FROM OLD.child_run_id THEN
        RAISE EXCEPTION 'subagent spawn child run binding may not be rewritten'
            USING ERRCODE = '42501';
    END IF;
    RETURN NEW;
END
$$;
