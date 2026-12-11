-- Model-backed agents hold no owner/admin authority in SQL either
-- (review finding AG-3, remaining gaps).
--
-- A company_agents row with adapter_type set is a model-backed agent. Whatever
-- its role says, it must carry no owner/admin authority: model-backed agents
-- are exactly the principals that dispatch tools, so an admin-titled model
-- would otherwise approve, delegate, and reconfigure on its own behalf.
--
-- The Rust gates add `adapter_type IS NULL` to their owner/admin checks. The
-- routines below re-check the same standing inside the database so the rule
-- survives a caller that reaches it by another route; they were rewritten
-- with CREATE OR REPLACE from their current definitions, changing only the
-- clauses marked here. CREATE OR REPLACE keeps each routine's owner and grants.
--
-- Still unguarded, deliberately out of this migration's scope: these check
-- owner/admin standing by principal token, verifier name, or bootstrap seed
-- rather than re-checking an acting principal by id, and each needs its own
-- fixture-backed change and test:
-- company_principal_token_issue, company_resolve_task_company_for_token,
-- company_flywheel_sealed_admin, company_apply_flywheel_canary_control,
-- company_flywheel_canary_controls_validate, company_reconciler_break_glass,
-- company_finalize_observed_si_cycle, company_review_human_authority_insert_guard,
-- company_review_live_human_owner_admin,
-- company_review_revoke_authority_on_agent_change,
-- company_delegation_bootstrap_seed_legacy_v18,
-- company_work_package_policy_bootstrap.

-- Gap 5: patch_agent could clear adapter_type on a model-backed admin and
-- hand it authority without company_agent_role_set re-checking the caller.
CREATE OR REPLACE FUNCTION public.company_agents_guard_privileged_role()
 RETURNS trigger
 LANGUAGE plpgsql
 SET search_path TO 'pg_catalog', 'public'
AS $function$
DECLARE
    table_owner NAME;
BEGIN
    -- Only privileged roles are constrained; ordinary role management
    -- (worker, reviewer, ...) stays available to the runtime.
    IF lower(coalesce(NEW.role, '')) NOT IN ('owner', 'admin') THEN
        RETURN NEW;
    END IF;

    -- An UPDATE that leaves `role` untouched is not an escalation, so editing
    -- an existing owner's briefing or budget stays permitted.
    -- The exception is an UPDATE that clears adapter_type: a model-backed
    -- owner/admin carries no authority (review finding AG-3), so rebinding it
    -- to a human principal grants owner/admin standing exactly as a promotion
    -- would, and it must pass the same gate.
    IF TG_OP = 'UPDATE' AND NEW.role IS NOT DISTINCT FROM OLD.role
       AND NOT (OLD.adapter_type IS NOT NULL AND NEW.adapter_type IS NULL) THEN
        RETURN NEW;
    END IF;

    SELECT pg_get_userbyid(relowner) INTO table_owner
      FROM pg_class WHERE oid = TG_RELID;

    IF current_user = table_owner THEN
        -- Reached through a SECURITY DEFINER routine, which has already
        -- checked the acting principal's standing.
        RETURN NEW;
    END IF;

    IF TG_OP = 'UPDATE' AND NEW.role IS NOT DISTINCT FROM OLD.role THEN
        RAISE EXCEPTION
            'clearing adapter_type on a model-backed % grants authority; give it a non-privileged role first, then promote it through company_agent_role_set (caller %)',
            lower(NEW.role), current_user
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    RAISE EXCEPTION
        'privileged company_agents role `%` may only be set through a definer routine, not by %',
        NEW.role, current_user
        USING ERRCODE = 'insufficient_privilege';
END
$function$;

-- Gap 4: the acting principal's standing is re-checked by id.
CREATE OR REPLACE FUNCTION public.company_agent_role_set(p_company_id uuid, p_actor_id uuid, p_agent_id uuid, p_new_role text)
 RETURNS text
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
DECLARE
    updated TEXT;
BEGIN
    IF lower(coalesce(p_new_role, '')) NOT IN ('owner', 'admin') THEN
        RAISE EXCEPTION 'company_agent_role_set handles privileged roles only'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.company_agents a
         WHERE a.id = p_actor_id
           AND a.company_id = p_company_id
           AND a.status = 'active'
           AND lower(a.role) IN ('owner', 'admin')
           AND a.adapter_type IS NULL
    ) THEN
        RAISE EXCEPTION
            'company_agent_role_set: active owner/admin principal required'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    UPDATE public.company_agents
       SET role = p_new_role, updated_at = now()
     WHERE company_id = p_company_id AND id = p_agent_id
    RETURNING role INTO updated;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'company_agent_role_set: unknown agent %', p_agent_id
            USING ERRCODE = 'no_data_found';
    END IF;
    RETURN updated;
END
$function$;

-- Gap 4: the acting principal's standing is re-checked by id.
CREATE OR REPLACE FUNCTION public.company_work_package_policy_set(p_company_id uuid, p_actor_id uuid, p_enforce_delegation boolean, p_require_principal_token boolean)
 RETURNS jsonb
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
DECLARE updated JSONB;
BEGIN
    IF p_enforce_delegation IS NULL AND p_require_principal_token IS NULL THEN
        RAISE EXCEPTION
            'company_work_package_policy_set: at least one policy field required'
            USING ERRCODE = 'check_violation';
    END IF;
    -- The acting principal must itself be an active owner/admin of this
    -- company. The handler checks this too; enforcing it here means the check
    -- survives a caller that reaches the database by another route.
    IF NOT EXISTS (
        SELECT 1 FROM company_agents a
         WHERE a.id = p_actor_id
           AND a.company_id = p_company_id
           AND a.status = 'active'
           AND lower(a.role) IN ('owner','admin')
           AND a.adapter_type IS NULL
    ) THEN
        RAISE EXCEPTION
            'company_work_package_policy_set: active owner/admin principal required for policy changes'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    UPDATE companies
       SET metadata = jsonb_set(
             COALESCE(metadata, '{}'::jsonb),
             '{work_package_policy}',
             COALESCE(metadata->'work_package_policy', '{}'::jsonb)
               || jsonb_strip_nulls(jsonb_build_object(
                    'enforce_delegation', p_enforce_delegation,
                    'require_principal_token', p_require_principal_token)),
             true)
     WHERE id = p_company_id
    RETURNING metadata->'work_package_policy' INTO updated;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'company_work_package_policy_set: unknown company %', p_company_id
            USING ERRCODE = 'no_data_found';
    END IF;
    RETURN COALESCE(updated, '{}'::jsonb);
END $function$;

-- Gap 4: the acting principal's standing is re-checked by id.
CREATE OR REPLACE FUNCTION public.company_delegation_expiry_warning_window_set(p_company_id uuid, p_actor_id uuid, p_threshold_seconds bigint, p_enabled boolean)
 RETURNS void
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
BEGIN
    -- The warning-window mutation is a tenant authority operation even when
    -- reached through the SECURITY DEFINER function.  Re-assert the
    -- transaction-local tenant binding and serialize it with delegation
    -- grants/revocations and the supervised sweep before reading or changing
    -- configuration.
    PERFORM public.company_authority_assert_tenant(p_company_id);
    PERFORM pg_advisory_xact_lock(
        hashtextextended(p_company_id::text, 7046029254386353131)
    );
    IF p_threshold_seconds IS NULL OR p_threshold_seconds < 1
       OR p_threshold_seconds > 2592000 THEN
        RAISE EXCEPTION USING ERRCODE = '22023',
            MESSAGE = 'delegation expiry warning window must be between 1 and 2592000 seconds';
    END IF;
    IF p_enabled IS NULL THEN
        RAISE EXCEPTION USING ERRCODE = '22023',
            MESSAGE = 'delegation expiry warning window enabled flag is required';
    END IF;
    -- Keep the conservative default present whenever configuration is changed.
    -- Materializing it before the cardinality check means a tenant cannot add
    -- four custom windows before its first sweep and thereby create five rows.
    INSERT INTO public.company_delegation_expiry_warning_windows(company_id, threshold_seconds)
    VALUES (p_company_id, 86400)
    ON CONFLICT DO NOTHING;
    IF NOT p_enabled AND p_threshold_seconds = 86400 THEN
        RAISE EXCEPTION USING ERRCODE = '22023',
            MESSAGE = 'the conservative 24-hour delegation expiry warning window cannot be disabled';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.company_agents
         WHERE company_id = p_company_id AND id = p_actor_id
           AND status = 'active' AND lower(role) IN ('owner', 'admin')
           AND adapter_type IS NULL
    ) THEN
        RAISE EXCEPTION USING ERRCODE = '42501',
            MESSAGE = 'active owner/admin principal required for expiry warning configuration';
    END IF;
    IF p_enabled THEN
        IF (SELECT count(*) FROM public.company_delegation_expiry_warning_windows
             WHERE company_id = p_company_id
               AND threshold_seconds <> p_threshold_seconds) >= 4 THEN
            RAISE EXCEPTION USING ERRCODE = '54000',
                MESSAGE = 'at most four delegation expiry warning windows may be configured';
        END IF;
        INSERT INTO public.company_delegation_expiry_warning_windows(company_id, threshold_seconds)
        VALUES (p_company_id, p_threshold_seconds)
        ON CONFLICT DO NOTHING;
    ELSE
        DELETE FROM public.company_delegation_expiry_warning_windows
         WHERE company_id = p_company_id AND threshold_seconds = p_threshold_seconds;
    END IF;
END;
$function$;

-- Gap 3: a chain whose root grantor is (or became) model-backed is not
-- effective. `company_active_delegation` and, in the shared checkout's pending
-- 20260926010000, `company_active_delegation_read` both delegate here.
-- Rust mirrors: review_artifacts.rs (grantor clause) and work_package_api.rs
-- (delegation list `effective`).
CREATE OR REPLACE FUNCTION public.company_active_delegation_legacy_v18(p_company_id uuid, p_actor text, p_scope text, p_lock boolean)
 RETURNS TABLE(id uuid, grantor text, action_scope text, expires_at text)
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
DECLARE
    leaf  public.company_delegations%ROWTYPE;
    chain UUID[];
BEGIN
    -- Candidate: the newest active grant naming this actor as grantee for this scope.
    SELECT d.* INTO leaf
      FROM public.company_delegations d
     WHERE d.company_id = p_company_id
       AND d.action_scope IN (p_scope, '*')
       AND d.status = 'active'
       AND d.expires_at > clock_timestamp()
       AND (
         (d.grantee_kind = 'company_agent' AND EXISTS (
            SELECT 1 FROM public.company_agents a
             WHERE a.company_id = p_company_id AND a.id = d.grantee_id
               AND a.name = p_actor AND a.status = 'active'))
         OR (d.grantee_kind = 'agent_binding' AND EXISTS (
            SELECT 1 FROM public.agent_bindings b
             WHERE b.company_id = p_company_id AND b.id = d.grantee_id
               AND b.label = p_actor AND b.status = 'active'))
       )
     ORDER BY d.created_at DESC
     LIMIT 1;

    IF NOT FOUND THEN
        RETURN;
    END IF;

    WITH RECURSIVE up(id, parent_id, hops) AS (
        SELECT d.id, d.parent_delegation_id, 0
          FROM public.company_delegations d
         WHERE d.id = leaf.id
        UNION ALL
        SELECT d.id, d.parent_delegation_id, up.hops + 1
          FROM up
          JOIN public.company_delegations d ON d.id = up.parent_id
         WHERE up.hops < 8
    )
    SELECT array_agg(up.id) INTO chain FROM up;

    -- Pin every link before judging any of it. The preflight caller skips this: it is
    -- a read-only projection and holds the company advisory lock for the whole request,
    -- so it has nothing to protect between decision and mutation.
    IF p_lock THEN
        PERFORM 1 FROM public.company_delegations d
          WHERE d.id = ANY(chain)
          FOR SHARE;
    END IF;

    -- Re-read under the lock: any link revoked or expired collapses the whole chain.
    IF EXISTS (
        SELECT 1 FROM public.company_delegations d
         WHERE d.id = ANY(chain)
           AND (d.status <> 'active'
                OR d.expires_at IS NULL
                OR d.expires_at <= clock_timestamp())
    ) THEN
        RETURN;
    END IF;

    -- The root of the chain still has to trace back to an owner/admin. Without this
    -- a sub-delegation would outlive the demotion of the executive who authorised it.
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_delegations d
          JOIN public.company_agents a
            ON a.company_id = p_company_id AND a.id = d.grantor_id
         WHERE d.id = ANY(chain)
           AND d.parent_delegation_id IS NULL
           AND d.grantor_kind = 'company_agent'
           AND a.status = 'active'
           AND lower(a.role) IN ('owner', 'admin')
           AND a.adapter_type IS NULL
    ) THEN
        RETURN;
    END IF;

    RETURN QUERY SELECT leaf.id, leaf.grantor, leaf.action_scope, leaf.expires_at::text;
END
$function$;

-- Gap 3, lockstep: only effective chains raise expiry alerts, so the root
-- predicate must match company_active_delegation_legacy_v18.
CREATE OR REPLACE FUNCTION public.company_delegation_expiry_alert_sweep(p_company_id uuid)
 RETURNS bigint
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
DECLARE
    delegation RECORD;
    alert_id UUID;
    emitted BIGINT := 0;
    remaining BIGINT;
    as_of TIMESTAMPTZ := clock_timestamp();
    chain_count BIGINT;
    chain_live BOOLEAN;
    chain_has_root BOOLEAN;
    chain_identity_bound BOOLEAN;
    chain_depth_exhausted BOOLEAN;
    chain_root_authorized BOOLEAN;
    warning_window RECORD;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);

    -- Serialize with grants, revocations, and projection repair for this
    -- tenant.  The expiry sweep itself is intentionally first so an already
    -- expired row cannot produce an approaching-expiry warning.
    PERFORM pg_advisory_xact_lock(
        hashtextextended(p_company_id::text, 7046029254386353131)
    );
    PERFORM public.company_delegation_expire_sweep(p_company_id);
    as_of := clock_timestamp();

    -- Materialize the documented default before scanning.  The first tick for
    -- a tenant must be able to emit an alert; inserting the row after the
    -- loops would defer that evidence by one whole worker interval.
    INSERT INTO public.company_delegation_expiry_warning_windows(company_id, threshold_seconds)
    VALUES (p_company_id, 86400)
    ON CONFLICT DO NOTHING;

    FOR warning_window IN
        SELECT window_row.threshold_seconds
          FROM public.company_delegation_expiry_warning_windows window_row
         WHERE window_row.company_id = p_company_id
         ORDER BY window_row.threshold_seconds
    LOOP
        FOR delegation IN
            SELECT d.id, d.grantor, d.grantee, d.grantor_kind, d.grantor_id,
                   d.grantee_kind, d.grantee_id, d.action_scope, d.expires_at
              FROM public.company_delegations d
             WHERE d.company_id = p_company_id
               AND d.status = 'active'
               AND d.expires_at > as_of
               AND d.expires_at <= as_of + warning_window.threshold_seconds * interval '1 second'
             ORDER BY d.expires_at, d.id
        LOOP
            -- Re-derive effective authority from the complete parent chain.
            -- A child row is not alertable when a parent is revoked/expired,
            -- identities are no longer active, the root grantor is not an
            -- owner/admin, or a corrupted cycle/depth truncation is present.
            WITH RECURSIVE chain AS (
                SELECT d.id, d.parent_delegation_id, d.status, d.expires_at,
                       d.grantor_kind, d.grantor_id, d.grantee_kind, d.grantee_id,
                       d.depth, ARRAY[d.id]::UUID[] AS path, 0 AS hops
                  FROM public.company_delegations d
                 WHERE d.company_id = p_company_id AND d.id = delegation.id
                UNION ALL
                SELECT parent.id, parent.parent_delegation_id, parent.status,
                       parent.expires_at, parent.grantor_kind, parent.grantor_id,
                       parent.grantee_kind, parent.grantee_id, parent.depth,
                       child.path || parent.id, child.hops + 1
                  FROM chain child
                  JOIN public.company_delegations parent
                    ON parent.company_id = p_company_id
                   AND parent.id = child.parent_delegation_id
                 WHERE child.hops < 4
                   AND NOT parent.id = ANY(child.path)
            )
            SELECT count(*),
                   bool_and(status = 'active' AND expires_at > as_of),
                   bool_or(parent_delegation_id IS NULL),
                   bool_and(
                       (grantor_kind = 'company_agent' AND EXISTS (
                           SELECT 1 FROM public.company_agents a
                            WHERE a.company_id = p_company_id AND a.id = chain.grantor_id
                              AND a.status = 'active'
                       )) OR
                       (grantor_kind = 'agent_binding' AND EXISTS (
                           SELECT 1 FROM public.agent_bindings b
                            WHERE b.company_id = p_company_id AND b.id = chain.grantor_id
                              AND b.status = 'active'
                       ))
                   ) AND bool_and(
                       (grantee_kind = 'company_agent' AND EXISTS (
                           SELECT 1 FROM public.company_agents a
                            WHERE a.company_id = p_company_id AND a.id = chain.grantee_id
                              AND a.status = 'active'
                       )) OR
                       (grantee_kind = 'agent_binding' AND EXISTS (
                           SELECT 1 FROM public.agent_bindings b
                            WHERE b.company_id = p_company_id AND b.id = chain.grantee_id
                              AND b.status = 'active'
                       ))
                   ),
                   bool_or(hops = 4 AND parent_delegation_id IS NOT NULL),
                   bool_or(
                       parent_delegation_id IS NULL
                       AND grantor_kind = 'company_agent'
                       AND EXISTS (
                           SELECT 1
                             FROM public.company_agents root_agent
                            WHERE root_agent.company_id = p_company_id
                              AND root_agent.id = chain.grantor_id
                              AND root_agent.status = 'active'
                              AND lower(root_agent.role) IN ('owner', 'admin')
                              AND root_agent.adapter_type IS NULL
                       )
                   )
              INTO chain_count, chain_live, chain_has_root, chain_identity_bound,
                   chain_depth_exhausted, chain_root_authorized
              FROM chain;

            IF chain_count = 0 OR NOT chain_live OR NOT chain_has_root
               OR NOT chain_identity_bound OR chain_depth_exhausted
               OR NOT chain_root_authorized THEN
                CONTINUE;
            END IF;

            remaining := GREATEST(
                0,
                floor(EXTRACT(EPOCH FROM (delegation.expires_at - as_of)))::BIGINT
            );
            INSERT INTO public.company_delegation_expiry_alerts(
                company_id, delegation_id, grantor, grantee, grantor_kind,
                grantor_id, grantee_kind, grantee_id, action_scope, expires_at,
                threshold_seconds, remaining_seconds, as_of
            ) VALUES (
                p_company_id, delegation.id, delegation.grantor, delegation.grantee,
                delegation.grantor_kind, delegation.grantor_id, delegation.grantee_kind,
                delegation.grantee_id, delegation.action_scope, delegation.expires_at,
                warning_window.threshold_seconds, remaining, as_of
            )
            ON CONFLICT (company_id, delegation_id, expires_at, threshold_seconds)
            DO NOTHING
            RETURNING id INTO alert_id;

            IF alert_id IS NOT NULL THEN
                -- `governance_events` is a retention-filtered view in the
                -- canonical schema and is intentionally not insertable.  The
                -- stored ledger is the append-only write authority; the view
                -- remains the read surface for operators.
                INSERT INTO public.governance_events_stored(
                    company_id, actor, action, subject_type, subject_id,
                    payload, severity, origin
                ) VALUES (
                    p_company_id,
                    'automation:delegation-expiry-alerts',
                    'company_delegation_expiry_alert',
                    'company_delegation_expiry_alert',
                    alert_id::text,
                    jsonb_build_object(
                        'schema', 'hsm.company_os.delegation_expiry_alert.v1',
                        'alert_id', alert_id,
                        'delegation_id', delegation.id,
                        'grantor', delegation.grantor,
                        'grantee', delegation.grantee,
                        'grantor_kind', delegation.grantor_kind,
                        'grantor_id', delegation.grantor_id,
                        'grantee_kind', delegation.grantee_kind,
                        'grantee_id', delegation.grantee_id,
                        'action_scope', delegation.action_scope,
                        'expires_at', delegation.expires_at,
                        'threshold_seconds', warning_window.threshold_seconds,
                        'remaining_seconds', remaining,
                        'as_of', as_of
                    ),
                    'warn',
                    'system'
                );
                emitted := emitted + 1;
            END IF;
            alert_id := NULL;
        END LOOP;
    END LOOP;
    RETURN emitted;
END;
$function$;

-- Gap 3: a model-backed owner/admin cannot mint a root grant.
CREATE OR REPLACE FUNCTION public.company_delegation_grant_legacy_v18(p_company_id uuid, p_grantor text, p_grantee text, p_scope text, p_expires_hours bigint, p_metadata jsonb, p_grantor_kind text, p_grantor_id uuid, p_grantee_kind text, p_grantee_id uuid, p_parent_delegation_id uuid DEFAULT NULL::uuid, p_redelegable boolean DEFAULT false)
 RETURNS TABLE(id uuid, expires_at text)
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
DECLARE
    parent public.company_delegations%ROWTYPE;
    new_depth SMALLINT := 0;
BEGIN
    IF p_scope IS NULL OR p_scope = '*' THEN
        RAISE EXCEPTION
            'company_delegation_grant: global platform authority is never grantable through a tenant delegation'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_expires_hours IS NULL OR p_expires_hours < 1 OR p_expires_hours > 2160 THEN
        RAISE EXCEPTION
            'company_delegation_grant: expires_hours must be between 1 and 2160, got %',
            coalesce(p_expires_hours::text, '<null>')
            USING ERRCODE = 'check_violation';
    END IF;

    IF p_parent_delegation_id IS NULL THEN
        -- Root grant: unchanged from 20260806100000.
        IF p_grantor_kind IS DISTINCT FROM 'company_agent' OR NOT EXISTS (
            SELECT 1 FROM public.company_agents a
             WHERE a.id = p_grantor_id
               AND a.company_id = p_company_id
               AND a.status = 'active'
               AND lower(a.role) IN ('owner','admin')
               AND a.adapter_type IS NULL
        ) THEN
            RAISE EXCEPTION
                'company_delegation_grant: grantor must be an active owner/admin company agent'
                USING ERRCODE = 'insufficient_privilege';
        END IF;
    ELSE
        -- Carve-out: authority comes from holding the parent, not from rank.
        SELECT * INTO parent FROM public.company_delegations d
         WHERE d.id = p_parent_delegation_id AND d.company_id = p_company_id;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'company_delegation_grant: parent delegation % not found in this company',
                p_parent_delegation_id USING ERRCODE = 'no_data_found';
        END IF;
        IF p_grantor_kind IS DISTINCT FROM parent.grantee_kind
           OR p_grantor_id IS DISTINCT FROM parent.grantee_id THEN
            RAISE EXCEPTION
                'company_delegation_grant: only the holder of delegation % may carve a grant out of it',
                p_parent_delegation_id USING ERRCODE = 'insufficient_privilege';
        END IF;
        IF NOT EXISTS (
            SELECT 1 FROM public.company_agents a
             WHERE a.id = p_grantor_id AND a.company_id = p_company_id AND a.status = 'active'
        ) THEN
            RAISE EXCEPTION
                'company_delegation_grant: sub-delegating grantor must be an active company agent'
                USING ERRCODE = 'insufficient_privilege';
        END IF;
        new_depth := (parent.depth + 1)::SMALLINT;
        -- Everything else — scope equality, lifetime, subtree containment, the
        -- redelegable flag, the depth cap — is asserted by the row trigger, so it holds
        -- for any writer, not just this routine.
    END IF;

    IF NOT (
        (p_grantee_kind = 'company_agent' AND EXISTS (
            SELECT 1 FROM public.company_agents g
             WHERE g.id = p_grantee_id AND g.company_id = p_company_id
               AND g.status = 'active'))
        OR
        (p_grantee_kind = 'agent_binding' AND EXISTS (
            SELECT 1 FROM public.agent_bindings b
             WHERE b.id = p_grantee_id AND b.company_id = p_company_id
               AND b.status = 'active'))
    ) THEN
        RAISE EXCEPTION
            'company_delegation_grant: grantee must resolve to an active registry identity'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    IF EXISTS (
        SELECT 1 FROM public.company_delegations d
         WHERE d.company_id = p_company_id
           AND d.grantee_kind = p_grantee_kind
           AND d.grantee_id = p_grantee_id
           AND d.action_scope = p_scope
           AND d.status = 'active'
           AND d.expires_at > now()
    ) THEN
        RAISE EXCEPTION
            'company_delegation_grant: an active delegation already covers this grantee and scope'
            USING ERRCODE = 'unique_violation';
    END IF;

    RETURN QUERY
    INSERT INTO public.company_delegations
        (company_id, grantor, grantee, action_scope, expires_at, metadata,
         grantor_kind, grantor_id, grantee_kind, grantee_id,
         parent_delegation_id, depth, redelegable)
    VALUES
        (p_company_id, p_grantor, p_grantee, p_scope,
         now() + make_interval(hours => p_expires_hours::int), p_metadata,
         p_grantor_kind, p_grantor_id, p_grantee_kind, p_grantee_id,
         p_parent_delegation_id, new_depth, coalesce(p_redelegable, false))
    RETURNING public.company_delegations.id,
              public.company_delegations.expires_at::text;
END
$function$;
