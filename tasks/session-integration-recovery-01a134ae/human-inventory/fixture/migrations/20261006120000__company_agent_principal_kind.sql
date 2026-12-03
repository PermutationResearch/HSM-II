-- Store whether a company agent row is a human or a model.
--
-- Until now `adapter_type IS NULL` meant "human". Any row created without a
-- runtime therefore became a human principal: industry-pack hires, API
-- creations that omitted adapter_type, and test fixtures. Those model agents
-- could decide human-only approvals (company_principal_is_model_driven) and
-- could not be suspended or flagged as malfunctioning.
--
-- `principal_kind` makes the classification explicit and fails closed:
--   * a row with a runtime (adapter_type set) is always 'model';
--   * an owner/admin row without a runtime is 'human' (unchanged doctrine,
--     review finding AG-3; creating or promoting one is member-reserved);
--   * any other row is 'model' unless it is inserted as 'human' explicitly,
--     and an existing worker's kind cannot be flipped by a plain UPDATE.
-- A model row without a runtime is now "model, runtime not set", not a human.
--
-- Owner/admin gates elsewhere test `lower(role) IN ('owner','admin') AND
-- adapter_type IS NULL`; the third constraint below keeps that predicate
-- equal to `principal_kind = 'human'` for owner/admin rows, so they need no
-- rewrite. The readers that ignore role switch to principal_kind here
-- (company_principal_is_model_driven) and in agent_oversight.rs.

ALTER TABLE public.company_agents
    ADD COLUMN principal_kind TEXT NOT NULL DEFAULT 'model';

UPDATE public.company_agents
   SET principal_kind = 'human'
 WHERE adapter_type IS NULL
   AND lower(role) IN ('owner', 'admin');

-- The trigger assigns the kind; the default only served the backfill.
ALTER TABLE public.company_agents
    ALTER COLUMN principal_kind DROP DEFAULT;

ALTER TABLE public.company_agents
    ADD CONSTRAINT company_agents_principal_kind_valid
        CHECK (principal_kind IN ('human', 'model')),
    ADD CONSTRAINT company_agents_human_has_no_runtime
        CHECK (principal_kind = 'model' OR adapter_type IS NULL),
    ADD CONSTRAINT company_agents_authority_kind_consistent
        CHECK (lower(role) NOT IN ('owner', 'admin')
               OR (principal_kind = 'human') = (adapter_type IS NULL));

CREATE OR REPLACE FUNCTION public.company_agents_principal_kind_assign()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.adapter_type IS NOT NULL THEN
        NEW.principal_kind := 'model';
    ELSIF lower(NEW.role) IN ('owner', 'admin') THEN
        NEW.principal_kind := 'human';
    ELSIF TG_OP = 'INSERT' THEN
        NEW.principal_kind := COALESCE(NEW.principal_kind, 'model');
    ELSIF NEW.principal_kind IS DISTINCT FROM OLD.principal_kind THEN
        RAISE EXCEPTION
            'company agent % is a % principal; a worker''s principal_kind cannot be changed directly (set adapter_type, or promote through company_agent_role_set)',
            NEW.name, OLD.principal_kind
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_agents_principal_kind_trg
    BEFORE INSERT OR UPDATE OF role, adapter_type, principal_kind
    ON public.company_agents
    FOR EACH ROW EXECUTE FUNCTION public.company_agents_principal_kind_assign();

-- Same body as 20261001130000 with the two agent-row clauses reading
-- principal_kind. The Rust twin is agent_oversight::principal_is_model_driven_tx.
CREATE OR REPLACE FUNCTION public.company_principal_is_model_driven(
    p_company_id UUID,
    p_principal TEXT
) RETURNS BOOLEAN
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT btrim(p_principal) LIKE 'run:%'
        OR EXISTS (
            SELECT 1 FROM public.company_agents AS agent
             WHERE agent.company_id = p_company_id
               AND agent.name = btrim(p_principal)
               AND agent.principal_kind = 'model')
        OR EXISTS (
            SELECT 1 FROM public.agent_bindings AS binding
             WHERE binding.company_id = p_company_id
               AND binding.label = btrim(p_principal))
        OR EXISTS (
            SELECT 1 FROM public.company_principal_tokens AS token
              LEFT JOIN public.company_agents AS agent
                ON agent.company_id = token.company_id
               AND agent.id = token.principal_id
             WHERE token.company_id = p_company_id
               AND token.principal = btrim(p_principal)
               AND token.status = 'active'
               AND (token.principal_kind = 'agent_binding'
                    OR (token.principal_kind = 'company_agent'
                        AND (agent.id IS NULL OR agent.principal_kind = 'model'))))
$$;
