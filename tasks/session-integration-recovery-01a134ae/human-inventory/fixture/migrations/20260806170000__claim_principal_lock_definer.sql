-- Restore the claim lane's locking read of the authority tables
-- (bead hsm-7pr8, slice-2 fallout — the Rust half).
--
-- 20260806140000 fixed the SQL half of this: a SECURITY INVOKER trigger taking
-- `SELECT ... FOR SHARE` on company_principal_tokens, refused once slice 2
-- revoked the runtime's UPDATE, because PostgreSQL requires UPDATE or DELETE
-- privilege for a locking clause and has no separate "may lock" privilege.
--
-- Two PRODUCTION RUST sites take the same lock and were missed by that pass,
-- because the sweep searched pg_proc for locking reads and searched Rust only
-- for INSERT/UPDATE/DELETE:
--
--   src/company_os/claim_preparation.rs          principal binding
--   src/company_os/claim_preparation/eligibility.rs  agent capability read
--
-- Both run as hsm_company_runtime on the production claim path, and both were
-- refused, so `POST .../flywheel/claim-offers` returned 500. Caught by
-- claim_safety_tests::runtime_role_can_prepare_and_replay_claim_without_raw_outbox_update,
-- which drives the handler through a runtime-role pool.
--
-- One routine serves both call sites: the WHERE clause is identical and only
-- the projection differs, so returning all four columns lets each caller select
-- what it needs without a second lock or a second round trip.
--
-- The lock is preserved rather than dropped. It pins the token and agent rows
-- so neither can be revoked between eligibility evaluation and the claim being
-- written — a TOCTOU window in an authorization check. Row locks are
-- transaction-scoped and a SECURITY DEFINER function runs inside the caller's
-- transaction, so the lock taken here holds for the caller exactly as the
-- inline query's did.
--
-- Semantics are preserved exactly: same predicate, same NULL behaviour, no
-- COALESCE added. A row that would have failed before still fails.

CREATE OR REPLACE FUNCTION public.company_claim_principal_lock(
    p_company_id   UUID,
    p_token_id     UUID,
    p_principal_id UUID,
    p_actor        TEXT
)
RETURNS TABLE (
    principal_id         UUID,
    capabilities         TEXT,
    adapter_config       JSONB,
    budget_monthly_cents INTEGER
)
LANGUAGE plpgsql
-- VOLATILE (the default), not STABLE: PostgreSQL refuses `SELECT ... FOR SHARE`
-- in a non-volatile function, because taking a row lock is a side effect.
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RETURN QUERY
    SELECT token.principal_id,
           agent.capabilities,
           agent.adapter_config,
           agent.budget_monthly_cents
      FROM public.company_principal_tokens token
      JOIN public.company_agents agent
        ON agent.company_id = token.company_id
       AND agent.id = token.principal_id
     WHERE token.company_id = p_company_id
       AND token.id = p_token_id
       AND token.principal_id = p_principal_id
       AND token.principal_kind = 'company_agent'
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND agent.status = 'active'
       AND agent.name = p_actor
       FOR SHARE OF token, agent;
END
$$;

COMMENT ON FUNCTION public.company_claim_principal_lock(UUID, UUID, UUID, TEXT) IS
    'Locked claim-eligibility lookup. SECURITY DEFINER because SELECT ... FOR SHARE needs UPDATE privilege, which hsm-7pr8 revoked from the runtime role. Reads and locks only; writes nothing.';

REVOKE ALL ON FUNCTION public.company_claim_principal_lock(UUID, UUID, UUID, TEXT) FROM PUBLIC;

-- ── The other two locking reads of this table ───────────────────────────────
--
-- Found by scanning whole SQL literals rather than a fixed line window, which
-- is how the first sweep missed them. Both are production and both were broken
-- by the same revoke; neither has a test that catches it, because the claim
-- test is the ONLY one that drives a handler through a runtime-role pool.
-- Everything else runs as a superuser test pool and never sees the denial.

-- work_package_governance: same agent-bound shape as the claim lock but keyed
-- by actor alone, without a caller-supplied principal_id.
CREATE OR REPLACE FUNCTION public.company_principal_agent_lock(
    p_company_id UUID,
    p_token_id   UUID,
    p_actor      TEXT
)
RETURNS UUID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    resolved UUID;
BEGIN
    SELECT token.principal_id
      INTO resolved
      FROM public.company_principal_tokens token
      JOIN public.company_agents agent
        ON agent.company_id = token.company_id
       AND agent.id = token.principal_id
     WHERE token.company_id = p_company_id
       AND token.id = p_token_id
       AND token.principal_kind = 'company_agent'
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND agent.status = 'active'
       AND agent.name = p_actor
       FOR SHARE OF token, agent;
    RETURN resolved;
END
$$;

-- flywheel_selector: the selection author's identity, locked so the token
-- cannot be revoked between authorship resolution and the decision write.
CREATE OR REPLACE FUNCTION public.company_selection_author_lock(
    p_company_id UUID,
    p_token_id   UUID
)
RETURNS TABLE (
    principal_token_id UUID,
    principal_kind     TEXT,
    principal_id       UUID
)
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RETURN QUERY
    SELECT token.id, token.principal_kind, token.principal_id
      FROM public.company_principal_tokens token
     WHERE token.company_id = p_company_id
       AND token.id = p_token_id
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND token.principal_kind IN ('company_agent', 'agent_binding')
       AND token.principal_id IS NOT NULL
       FOR SHARE;
END
$$;

-- work_package_api token rotation: FOR UPDATE, so a concurrent rotate or revoke
-- cannot interleave. Returns the principal and drives the 404.
CREATE OR REPLACE FUNCTION public.company_principal_token_lock_for_rotation(
    p_company_id UUID,
    p_token_id   UUID
)
RETURNS TEXT
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    resolved TEXT;
BEGIN
    SELECT token.principal
      INTO resolved
      FROM public.company_principal_tokens token
     WHERE token.company_id = p_company_id
       AND token.id = p_token_id
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > now())
       FOR UPDATE;
    RETURN resolved;
END
$$;

REVOKE ALL ON FUNCTION public.company_principal_agent_lock(UUID, UUID, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_selection_author_lock(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_principal_token_lock_for_rotation(UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_claim_principal_lock(UUID, UUID, UUID, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_principal_agent_lock(UUID, UUID, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_selection_author_lock(UUID, UUID)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_principal_token_lock_for_rotation(UUID, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;
