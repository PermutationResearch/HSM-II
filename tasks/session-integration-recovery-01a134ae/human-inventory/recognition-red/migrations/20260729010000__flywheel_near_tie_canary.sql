-- Default-off, operator-approved near-tie exploration canary.
--
-- This migration does not enable exploration. It adds an append-only approval /
-- revocation ledger and a database validator for the only live canary shape:
-- task-choice rank 1 vs rank 2 at exact 0.9/0.1 propensities. The selection is
-- still advisory; canonical claim, admission, lease, budget, capability, human
-- gate, tool, promotion, and settlement authority remain unchanged.

CREATE SEQUENCE company_flywheel_canary_control_seq AS BIGINT;

-- A randomized handoff must carry the exact authenticated identity that was
-- revalidated during claim preparation. Legacy/non-canary handoffs remain
-- nullable; the executor recheck below fails closed for a randomized handoff
-- unless both identities are present and still live.
ALTER TABLE company_flywheel_claim_handoffs
    ADD COLUMN claim_principal_token_id UUID REFERENCES company_principal_tokens(id),
    ADD COLUMN claim_principal_id UUID REFERENCES company_agents(id),
    ADD CONSTRAINT company_flywheel_claim_handoffs_principal_binding_chk CHECK (
        (claim_principal_token_id IS NULL)=(claim_principal_id IS NULL)
    );

CREATE TABLE company_flywheel_exploration_canary_controls (
    id                      UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    policy_version          TEXT NOT NULL,
    action                  TEXT NOT NULL,
    supersedes_id           UUID,
    max_score_gap           BIGINT,
    blast_radius_bps        SMALLINT,
    approval_expires_at     TIMESTAMPTZ,
    reason                  TEXT NOT NULL,
    actor                   TEXT NOT NULL,
    receipt_id              UUID NOT NULL,
    ledger_sequence         BIGINT NOT NULL DEFAULT
                                nextval('company_flywheel_canary_control_seq'::regclass),
    created_at              TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT uq_company_flywheel_canary_controls_company_id UNIQUE(company_id,id),
    CONSTRAINT company_flywheel_canary_controls_receipt_fk
        FOREIGN KEY(company_id,receipt_id) REFERENCES governance_events(company_id,id),
    CONSTRAINT company_flywheel_canary_controls_receipt_uniq UNIQUE(receipt_id),
    CONSTRAINT company_flywheel_canary_controls_supersedes_fk
        FOREIGN KEY(company_id,supersedes_id)
        REFERENCES company_flywheel_exploration_canary_controls(company_id,id),
    CONSTRAINT company_flywheel_canary_controls_policy_chk
        CHECK (policy_version='hsm.flywheel.near-tie-canary.v1'),
    CONSTRAINT company_flywheel_canary_controls_action_chk
        CHECK (action IN ('approve','revoke')),
    CONSTRAINT company_flywheel_canary_controls_shape_chk CHECK (
        (
            action='approve'
            AND supersedes_id IS NULL
            AND max_score_gap BETWEEN 0 AND 100
            AND blast_radius_bps BETWEEN 100 AND 500
            AND approval_expires_at>created_at
        ) OR (
            action='revoke'
            AND supersedes_id IS NOT NULL
            AND max_score_gap IS NULL
            AND blast_radius_bps IS NULL
            AND approval_expires_at IS NULL
        )
    ),
    CONSTRAINT company_flywheel_canary_controls_reason_chk
        CHECK (btrim(reason)<>'' AND char_length(reason)<=500),
    CONSTRAINT company_flywheel_canary_controls_actor_chk
        CHECK (btrim(actor)<>'' AND char_length(actor)<=200),
    CONSTRAINT company_flywheel_canary_controls_sequence_uniq UNIQUE(ledger_sequence)
);

ALTER SEQUENCE company_flywheel_canary_control_seq
    OWNED BY company_flywheel_exploration_canary_controls.ledger_sequence;

CREATE UNIQUE INDEX uq_company_flywheel_canary_controls_revoke_once
    ON company_flywheel_exploration_canary_controls(company_id,supersedes_id)
    WHERE supersedes_id IS NOT NULL;
CREATE INDEX idx_company_flywheel_canary_controls_effective
    ON company_flywheel_exploration_canary_controls(
        company_id,policy_version,ledger_sequence DESC
    );

-- Canary activation is deliberately narrower than the legacy runtime identity
-- lifecycle.  The runtime role can still maintain company_agents and
-- company_principal_tokens for ordinary product flows, so snapshot the
-- owner/admin bearer authorities that existed under migration authority.  A
-- runtime-minted or rewritten identity cannot enroll itself into this sealed
-- allowlist.  Future enrollment is an explicit migration/reconciliation act.
CREATE TABLE company_flywheel_canary_admin_authorities (
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    principal_token_id      UUID NOT NULL REFERENCES company_principal_tokens(id),
    principal_id            UUID NOT NULL REFERENCES company_agents(id),
    principal_name          TEXT NOT NULL,
    principal_role          TEXT NOT NULL,
    token_hash              TEXT NOT NULL,
    token_expires_at        TIMESTAMPTZ,
    enrolled_at             TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(company_id,principal_token_id),
    CONSTRAINT company_flywheel_canary_admin_authority_role_chk
        CHECK (principal_role IN ('owner','admin')),
    CONSTRAINT company_flywheel_canary_admin_authority_name_chk
        CHECK (btrim(principal_name)<>''),
    CONSTRAINT company_flywheel_canary_admin_authority_hash_chk
        CHECK (token_hash~'^[0-9a-f]{64}$')
);

INSERT INTO company_flywheel_canary_admin_authorities(
    company_id,principal_token_id,principal_id,principal_name,principal_role,
    token_hash,token_expires_at
)
SELECT token.company_id,token.id,token.principal_id,agent.name,lower(agent.role),
       token.token_hash,token.expires_at
  FROM company_principal_tokens token
  JOIN company_agents agent
    ON agent.company_id=token.company_id AND agent.id=token.principal_id
 WHERE token.principal_kind='company_agent' AND token.status='active'
   AND agent.status='active' AND lower(agent.role) IN ('owner','admin')
   AND (token.expires_at IS NULL OR token.expires_at>clock_timestamp())
ON CONFLICT DO NOTHING;

-- Every spend writer, including legacy raw-DML callers, participates in the
-- same company-scoped lock as canary execution.  This closes the read/begin
-- TOCTOU without relying on each application writer remembering the protocol.
CREATE OR REPLACE FUNCTION public.company_spend_budget_lock()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    target_company_id UUID;
BEGIN
    IF TG_OP='DELETE' THEN
        target_company_id := OLD.company_id;
    ELSE
        target_company_id := NEW.company_id;
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.company-budget.v1'),hashtext(target_company_id::text)
    );
    IF TG_OP='DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER company_spend_events_budget_lock
BEFORE INSERT OR UPDATE OR DELETE ON spend_events
FOR EACH ROW EXECUTE FUNCTION public.company_spend_budget_lock();

-- Runtime graph maintenance historically permits INSERT and UPDATE of
-- dependency edge identity.  Once a randomized claim is prepared, freeze that
-- exact edge set.  DELETE is safety-monotone; additions and in-place rewrites
-- could otherwise appear after the executor's task-lock statement snapshot.
CREATE OR REPLACE FUNCTION public.company_flywheel_canary_dependency_guard()
RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    guarded BOOLEAN;
BEGIN
    IF TG_OP='UPDATE'
       AND NEW.company_id IS NOT DISTINCT FROM OLD.company_id
       AND NEW.task_id IS NOT DISTINCT FROM OLD.task_id
       AND NEW.depends_on_task_id IS NOT DISTINCT FROM OLD.depends_on_task_id THEN
        RETURN NEW;
    END IF;
    -- Take the same current-task FK-strength lock before reading prepared
    -- authority.  If claim preparation still owns FOR UPDATE, this statement
    -- waits; the following SPI statement then observes the committed prepared
    -- operation instead of grandfathering an INSERT that began earlier.
    IF TG_OP='INSERT' THEN
        PERFORM task.id
          FROM public.tasks task
          JOIN (
              SELECT NEW.company_id AS company_id,NEW.task_id AS task_id
              UNION
              SELECT NEW.company_id,NEW.depends_on_task_id
          ) scope ON scope.company_id=task.company_id AND scope.task_id=task.id
         ORDER BY task.company_id,task.id
         FOR KEY SHARE OF task;
    ELSE
        PERFORM task.id
          FROM public.tasks task
          JOIN (
              SELECT NEW.company_id AS company_id,NEW.task_id AS task_id
              UNION
              SELECT NEW.company_id,NEW.depends_on_task_id
              UNION
              SELECT OLD.company_id,OLD.task_id
              UNION
              SELECT OLD.company_id,OLD.depends_on_task_id
          ) scope ON scope.company_id=task.company_id AND scope.task_id=task.id
         ORDER BY task.company_id,task.id
         FOR KEY SHARE OF task;
    END IF;
    SELECT EXISTS (
        SELECT 1
          FROM public.company_bead_outbox_operations operation
          JOIN public.company_flywheel_claim_handoffs handoff
            ON handoff.company_id=operation.company_id
           AND handoff.operation_id=operation.id
          JOIN public.company_flywheel_selection_decisions decision
            ON decision.company_id=handoff.company_id
           AND decision.id=handoff.decision_id
          JOIN public.company_flywheel_exploration_decisions exploration
            ON exploration.company_id=decision.company_id
           AND exploration.selection_decision_id=decision.id
           AND exploration.assignment_mode='randomized_canary'
         WHERE operation.company_id=NEW.company_id
           AND operation.task_id=NEW.task_id
           AND operation.operation='claim'
           AND operation.status='prepared'
    ) INTO guarded;
    IF TG_OP='UPDATE' AND NOT guarded THEN
        SELECT EXISTS (
            SELECT 1
              FROM public.company_bead_outbox_operations operation
              JOIN public.company_flywheel_claim_handoffs handoff
                ON handoff.company_id=operation.company_id
               AND handoff.operation_id=operation.id
              JOIN public.company_flywheel_selection_decisions decision
                ON decision.company_id=handoff.company_id
               AND decision.id=handoff.decision_id
              JOIN public.company_flywheel_exploration_decisions exploration
                ON exploration.company_id=decision.company_id
               AND exploration.selection_decision_id=decision.id
               AND exploration.assignment_mode='randomized_canary'
             WHERE operation.company_id=OLD.company_id
               AND operation.task_id=OLD.task_id
               AND operation.operation='claim'
               AND operation.status='prepared'
        ) INTO guarded;
    END IF;
    IF guarded THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='prepared randomized canary claim freezes dependency edge additions and identity';
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER company_flywheel_canary_dependency_guard
BEFORE INSERT OR UPDATE ON task_dependencies
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_canary_dependency_guard();

CREATE OR REPLACE FUNCTION public.company_bind_flywheel_claim_handoff(
    p_decision_id UUID,p_company_id UUID,p_operation_id UUID,p_actor TEXT,
    p_principal_token TEXT,p_principal_token_id UUID
) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    token_row RECORD;
    operation_row RECORD;
    decision_row RECORD;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF NULLIF(btrim(p_actor),'') IS NULL
       OR NULLIF(btrim(p_principal_token),'') IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid claim handoff identity';
    END IF;
    SELECT token.id,token.principal_id,agent.name
      INTO STRICT token_row
      FROM public.company_principal_tokens token
      JOIN public.company_agents agent
        ON agent.company_id=token.company_id AND agent.id=token.principal_id
     WHERE token.company_id=p_company_id AND token.id=p_principal_token_id
       AND token.token_hash=encode(sha256(convert_to(btrim(p_principal_token),'UTF8')),'hex')
       AND token.principal_kind='company_agent' AND token.status='active'
       AND (token.expires_at IS NULL OR token.expires_at>clock_timestamp())
       AND agent.status='active' AND agent.name=btrim(p_actor)
     FOR SHARE OF token,agent;
    SELECT operation.* INTO STRICT operation_row
      FROM public.company_bead_outbox_operations operation
     WHERE operation.company_id=p_company_id AND operation.id=p_operation_id
     FOR SHARE;
    SELECT decision.* INTO STRICT decision_row
      FROM public.company_flywheel_selection_decisions decision
     WHERE decision.company_id=p_company_id AND decision.id=p_decision_id
     FOR SHARE;
    IF operation_row.operation<>'claim' OR operation_row.status<>'prepared'
       OR operation_row.task_id IS DISTINCT FROM decision_row.task_id
       OR operation_row.created_by IS DISTINCT FROM token_row.name
       OR decision_row.company_agent_id IS DISTINCT FROM token_row.principal_id
       OR decision_row.agent_ref IS DISTINCT FROM token_row.name
       OR NULLIF(btrim(decision_row.recommendation->'bead_evidence'->>'bead_id'),'')
            IS DISTINCT FROM operation_row.bead_id THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='claim handoff is not bound to the authenticated decision principal';
    END IF;
    INSERT INTO public.company_flywheel_claim_handoffs(
        decision_id,company_id,operation_id,
        claim_principal_token_id,claim_principal_id
    ) VALUES (
        p_decision_id,p_company_id,p_operation_id,
        token_row.id,token_row.principal_id
    );
END $$;

CREATE OR REPLACE FUNCTION public.company_flywheel_canary_controls_validate()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    target public.company_flywheel_exploration_canary_controls%ROWTYPE;
    receipt_actor TEXT;
    receipt_action TEXT;
    receipt_subject_type TEXT;
    receipt_subject_id TEXT;
    receipt_origin TEXT;
    receipt_payload JSONB;
    receipt_created_at TIMESTAMPTZ;
    receipt_token_id UUID;
    receipt_admin_count INTEGER;
    receipt_found BOOLEAN;
BEGIN
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.flywheel.near-tie-canary.v1'),
        hashtext(NEW.company_id::text)
    );
    IF NEW.action='revoke' THEN
        SELECT * INTO target
          FROM public.company_flywheel_exploration_canary_controls control
         WHERE control.company_id=NEW.company_id AND control.id=NEW.supersedes_id;
        IF NOT FOUND OR target.action<>'approve' OR target.policy_version<>NEW.policy_version THEN
            RAISE EXCEPTION 'canary revocation must target a same-company approval';
        END IF;
    END IF;
    SELECT event.actor,event.action,event.subject_type,event.subject_id,
           event.origin,event.payload,event.created_at
      INTO receipt_actor,receipt_action,receipt_subject_type,receipt_subject_id,
           receipt_origin,receipt_payload,receipt_created_at
      FROM public.governance_events event
     WHERE event.company_id=NEW.company_id AND event.id=NEW.receipt_id;
    receipt_found := FOUND;
    receipt_token_id := (receipt_payload->'governance'->>'principal_token_id')::uuid;
    SELECT count(*)::integer INTO receipt_admin_count
      FROM public.company_principal_tokens token
      JOIN public.company_agents agent
        ON agent.company_id=token.company_id AND agent.id=token.principal_id
      JOIN public.company_flywheel_canary_admin_authorities authority
        ON authority.company_id=token.company_id
       AND authority.principal_token_id=token.id
       AND authority.principal_id=token.principal_id
     WHERE token.company_id=NEW.company_id AND token.id=receipt_token_id
       AND token.principal_kind='company_agent' AND token.status='active'
       AND (token.expires_at IS NULL OR token.expires_at>NEW.created_at)
       AND agent.status='active' AND agent.name=NEW.actor
       AND lower(agent.role) IN ('owner','admin')
       AND authority.principal_name=agent.name
       AND authority.principal_role=lower(agent.role)
       AND authority.token_hash=token.token_hash
       AND authority.token_expires_at IS NOT DISTINCT FROM token.expires_at;
    IF NOT receipt_found
       OR receipt_actor IS DISTINCT FROM NEW.actor
       OR receipt_action IS DISTINCT FROM (CASE NEW.action
            WHEN 'approve' THEN 'authored_flywheel_canary_approved'
            ELSE 'authored_flywheel_canary_revoked'
          END)
       OR receipt_subject_type IS DISTINCT FROM 'flywheel_exploration_canary'
       OR receipt_subject_id IS DISTINCT FROM NEW.policy_version
       OR receipt_origin IS DISTINCT FROM 'system'
       OR receipt_payload->>'schema'
            IS DISTINCT FROM 'hsm.flywheel.near-tie-canary-control.v1'
       OR receipt_payload->>'action' IS DISTINCT FROM NEW.action
       OR receipt_payload->>'policy_version' IS DISTINCT FROM NEW.policy_version
       OR receipt_payload->>'supersedes_id' IS DISTINCT FROM NEW.supersedes_id::text
       OR receipt_payload->>'max_score_gap' IS DISTINCT FROM NEW.max_score_gap::text
       OR receipt_payload->>'blast_radius_bps' IS DISTINCT FROM NEW.blast_radius_bps::text
       OR (receipt_payload->>'approval_expires_at')::timestamptz
            IS DISTINCT FROM NEW.approval_expires_at
       OR receipt_payload->>'reason' IS DISTINCT FROM NEW.reason THEN
        RAISE EXCEPTION 'canary control receipt does not exactly bind the control row';
    END IF;
    IF receipt_payload->>'control_id' IS DISTINCT FROM NEW.id::text
       OR (receipt_payload->>'control_created_at')::timestamptz
            IS DISTINCT FROM NEW.created_at
       OR (receipt_payload->>'control_ledger_sequence')::bigint
            IS DISTINCT FROM NEW.ledger_sequence
       OR receipt_created_at IS DISTINCT FROM NEW.created_at
       OR receipt_payload->'governance'->>'auth_mode' IS DISTINCT FROM 'principal_token'
       OR receipt_payload->'governance'->>'authenticated_principal'
            IS DISTINCT FROM NEW.actor
       OR receipt_admin_count<>1 THEN
        RAISE EXCEPTION 'canary control receipt lacks exact authenticated admin provenance';
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER company_flywheel_canary_controls_validate
BEFORE INSERT ON company_flywheel_exploration_canary_controls
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_canary_controls_validate();

CREATE OR REPLACE FUNCTION public.company_flywheel_canary_controls_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION 'company_flywheel_exploration_canary_controls is append-only';
END $$;

CREATE TRIGGER company_flywheel_canary_controls_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_exploration_canary_controls
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_canary_controls_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_apply_flywheel_canary_control(
    p_company_id UUID,
    p_principal_token TEXT,
    p_action TEXT,
    p_reason TEXT,
    p_max_score_gap BIGINT,
    p_blast_radius_bps SMALLINT,
    p_approval_expires_at TIMESTAMPTZ
) RETURNS public.company_flywheel_exploration_canary_controls
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    bound_company_id UUID;
    token_id UUID;
    authenticated_actor TEXT;
    latest public.company_flywheel_exploration_canary_controls%ROWTYPE;
    control_id UUID := gen_random_uuid();
    receipt_id UUID := gen_random_uuid();
    control_sequence BIGINT;
    control_created_at TIMESTAMPTZ := clock_timestamp();
    supersedes_id UUID;
    control public.company_flywheel_exploration_canary_controls%ROWTYPE;
    payload JSONB;
BEGIN
    bound_company_id := app_current_company_id();
    IF bound_company_id IS NULL OR bound_company_id IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF NULLIF(btrim(p_principal_token),'') IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='authenticated owner or admin token required';
    END IF;
    SELECT token.id,agent.name INTO token_id,authenticated_actor
      FROM public.company_principal_tokens token
      JOIN public.company_agents agent
        ON agent.company_id=token.company_id AND agent.id=token.principal_id
      JOIN public.company_flywheel_canary_admin_authorities authority
        ON authority.company_id=token.company_id
       AND authority.principal_token_id=token.id
       AND authority.principal_id=token.principal_id
     WHERE token.company_id=p_company_id
       AND token.token_hash=encode(
           sha256(convert_to(btrim(p_principal_token),'UTF8')),'hex'
       )
       AND token.principal_kind='company_agent' AND token.status='active'
       AND (token.expires_at IS NULL OR token.expires_at>control_created_at)
       AND agent.status='active' AND lower(agent.role) IN ('owner','admin')
       AND authority.principal_name=agent.name
       AND authority.principal_role=lower(agent.role)
       AND authority.token_hash=token.token_hash
       AND authority.token_expires_at IS NOT DISTINCT FROM token.expires_at
     FOR SHARE OF token,agent;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='authenticated owner or admin token required';
    END IF;
    IF p_action NOT IN ('approve','revoke')
       OR btrim(COALESCE(p_reason,''))=''
       OR char_length(p_reason)>500 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid canary control action or reason';
    END IF;

    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.flywheel.near-tie-canary.v1'),hashtext(p_company_id::text)
    );
    SELECT * INTO latest
      FROM public.company_flywheel_exploration_canary_controls candidate
     WHERE candidate.company_id=p_company_id
       AND candidate.policy_version='hsm.flywheel.near-tie-canary.v1'
     ORDER BY candidate.ledger_sequence DESC LIMIT 1;
    IF p_action='approve' THEN
        IF FOUND AND latest.action='approve'
           AND latest.approval_expires_at>control_created_at THEN
            RAISE EXCEPTION USING ERRCODE='23505',MESSAGE='an unexpired canary approval is already active';
        END IF;
        IF p_max_score_gap NOT BETWEEN 0 AND 100
           OR p_blast_radius_bps NOT BETWEEN 100 AND 500
           OR p_approval_expires_at<=control_created_at
           OR p_approval_expires_at>control_created_at+interval '7 days' THEN
            RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid bounded canary approval';
        END IF;
        supersedes_id := NULL;
    ELSE
        IF NOT FOUND OR latest.action<>'approve'
           OR latest.approval_expires_at<=control_created_at THEN
            RAISE EXCEPTION USING ERRCODE='23505',MESSAGE='no active canary approval exists to revoke';
        END IF;
        IF p_max_score_gap IS NOT NULL OR p_blast_radius_bps IS NOT NULL
           OR p_approval_expires_at IS NOT NULL THEN
            RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='revocation cannot carry approval bounds';
        END IF;
        supersedes_id := latest.id;
    END IF;

    control_sequence := nextval('public.company_flywheel_canary_control_seq'::regclass);
    payload := jsonb_build_object(
        'schema','hsm.flywheel.near-tie-canary-control.v1',
        'action',p_action,
        'policy_version','hsm.flywheel.near-tie-canary.v1',
        'supersedes_id',supersedes_id,
        'max_score_gap',p_max_score_gap,
        'blast_radius_bps',p_blast_radius_bps,
        'approval_expires_at',p_approval_expires_at,
        'reason',p_reason,
        'control_id',control_id,
        'control_created_at',control_created_at,
        'control_ledger_sequence',control_sequence,
        'governance',jsonb_build_object(
            'auth_mode','principal_token',
            'principal_token_id',token_id,
            'authenticated_principal',authenticated_actor,
            'scope','tasks:*'
        )
    );
    INSERT INTO public.governance_events(
        id,company_id,actor,action,subject_type,subject_id,payload,
        severity,origin,created_at
    ) VALUES(
        receipt_id,p_company_id,authenticated_actor,
        CASE p_action WHEN 'approve' THEN 'authored_flywheel_canary_approved'
                      ELSE 'authored_flywheel_canary_revoked' END,
        'flywheel_exploration_canary','hsm.flywheel.near-tie-canary.v1',payload,
        'warning','system',control_created_at
    );
    INSERT INTO public.company_flywheel_exploration_canary_controls(
        id,company_id,policy_version,action,supersedes_id,max_score_gap,
        blast_radius_bps,approval_expires_at,reason,actor,receipt_id,
        ledger_sequence,created_at
    ) VALUES(
        control_id,p_company_id,'hsm.flywheel.near-tie-canary.v1',p_action,
        supersedes_id,p_max_score_gap,p_blast_radius_bps,p_approval_expires_at,
        p_reason,authenticated_actor,receipt_id,control_sequence,control_created_at
    ) RETURNING * INTO control;
    UPDATE public.company_principal_tokens
       SET last_used_at=control_created_at
     WHERE company_id=p_company_id AND id=token_id;
    RETURN control;
END $$;

ALTER TABLE company_flywheel_exploration_decisions
    DROP CONSTRAINT company_flywheel_exploration_mode_chk;
ALTER TABLE company_flywheel_exploration_decisions
    ADD CONSTRAINT company_flywheel_exploration_mode_chk CHECK (
        assignment_mode IN ('deterministic_shadow','randomized_shadow','randomized_canary')
    );

CREATE UNIQUE INDEX uq_company_flywheel_exploration_canary_company_day
    ON company_flywheel_exploration_decisions(
        company_id,((decision_time AT TIME ZONE 'UTC')::date)
    ) WHERE assignment_mode='randomized_canary';

CREATE OR REPLACE FUNCTION public.company_flywheel_exploration_canary_validate()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    control public.company_flywheel_exploration_canary_controls%ROWTYPE;
    candidate_identity TEXT;
    slate_binding TEXT;
    expected_slate_digest TEXT;
    rng_binding TEXT;
    rng_hash BYTEA;
    rng_counter NUMERIC;
    expected_rng_draw NUMERIC;
    expected_rank SMALLINT;
    rank_one_score BIGINT;
    rank_two_score BIGINT;
    unsafe_count INTEGER;
    live_unsafe_count INTEGER;
    selection_count BIGINT;
    prior_canary_count BIGINT;
BEGIN
    IF NEW.assignment_mode<>'randomized_canary' THEN
        RETURN NEW;
    END IF;

    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.flywheel.near-tie-canary.v1'),
        hashtext(NEW.company_id::text)
    );
    SELECT * INTO control
      FROM public.company_flywheel_exploration_canary_controls candidate
     WHERE candidate.company_id=NEW.company_id
       AND candidate.policy_version='hsm.flywheel.near-tie-canary.v1'
     ORDER BY candidate.ledger_sequence DESC
     LIMIT 1;
    IF NOT FOUND OR control.action<>'approve'
       OR control.created_at>NEW.decision_time
       OR control.approval_expires_at<=clock_timestamp()
       OR control.approval_expires_at<=NEW.decision_time
       OR NEW.operator_response<>'approved'
       OR NEW.policy_snapshot->>'control_id' IS DISTINCT FROM control.id::text
       OR NEW.policy_snapshot->>'canary_policy_version' IS DISTINCT FROM control.policy_version
       OR (NEW.policy_snapshot->>'max_score_gap')::bigint IS DISTINCT FROM control.max_score_gap
       OR (NEW.policy_snapshot->>'blast_radius_bps')::smallint IS DISTINCT FROM control.blast_radius_bps
       OR (NEW.policy_snapshot->>'approval_expires_at')::timestamptz
            IS DISTINCT FROM control.approval_expires_at
       OR NEW.policy_snapshot->>'risk_stratum' IS DISTINCT FROM 'low-risk-no-urgent-deadline-no-capability-budget-headroom-v1'
       OR NEW.fallback_reason IS NOT NULL
       OR NEW.rng_algorithm IS DISTINCT FROM 'sha256-counter-v2'
       OR NEW.rng_seed IS NULL OR NEW.rng_seed !~ '^[0-9a-f]{64}$'
       OR NEW.rng_draw IS NULL OR NEW.rng_draw<0 OR NEW.rng_draw>=1 THEN
        RAISE EXCEPTION 'randomized canary lacks an active exact operator approval';
    END IF;

    SELECT string_agg(
               candidate.rank::text || ':' || candidate.task_id::text || ':' ||
               candidate.score::text || ':' || candidate.score_components_digest || ':' ||
               candidate.capability_fit || ':' || candidate.evidence_status || ':' ||
               COALESCE(candidate.evidence_snapshot_digest,'-'),
               ',' ORDER BY candidate.rank
           ),
           min(candidate.score) FILTER (WHERE candidate.rank=1),
           min(candidate.score) FILTER (WHERE candidate.rank=2)
      INTO candidate_identity,rank_one_score,rank_two_score
      FROM public.company_flywheel_selection_slate_candidates candidate
     WHERE candidate.company_id=NEW.company_id AND candidate.slate_id=NEW.slate_id;
    slate_binding := 'hsm.flywheel.canary-slate-context-v1'
        || E'\ncompany_id=' || NEW.company_id::text
        || E'\ncandidates=' || candidate_identity;
    expected_slate_digest := encode(sha256(convert_to(slate_binding,'UTF8')),'hex');
    IF NEW.policy_snapshot->>'slate_context_digest' IS DISTINCT FROM expected_slate_digest
       OR rank_one_score IS NULL OR rank_two_score IS NULL
       OR abs(rank_one_score-rank_two_score)>control.max_score_gap THEN
        RAISE EXCEPTION 'randomized canary is not bound to an approved near-tie slate';
    END IF;

    SELECT count(*)::integer INTO unsafe_count
      FROM public.company_flywheel_selection_slate_candidates candidate
      JOIN public.tasks task
        ON task.company_id=candidate.company_id AND task.id=candidate.task_id
     WHERE candidate.company_id=NEW.company_id
       AND candidate.slate_id=NEW.slate_id
       AND candidate.rank IN (1,2)
       AND (
           task.state<>'open' OR task.requires_human
           OR candidate.evidence_status NOT IN ('current','not_linked')
           OR jsonb_array_length(candidate.required_skills)<>0
           OR NOT EXISTS (
               SELECT 1 FROM jsonb_array_elements(candidate.score_components) component
                WHERE component->>'name'='priority'
                  AND (component->>'value')::bigint<=0
           )
           OR NOT EXISTS (
               SELECT 1 FROM jsonb_array_elements(candidate.score_components) component
                WHERE component->>'name'='urgency'
                  AND (component->>'contribution')::bigint=0
           )
           OR EXISTS (
               SELECT 1
                 FROM unnest(ARRAY[
                     'company_daily_budget_cents','agent_monthly_budget_cents'
                 ]) required_component
                WHERE NOT EXISTS (
                    SELECT 1 FROM jsonb_array_elements(candidate.score_components) component
                     WHERE component->>'name'=required_component
                       AND component->>'detail' LIKE 'status=available;%'
                       AND (component->>'value')::bigint>=0
                       AND split_part(component->>'detail','limit=',2)::bigint>
                           (component->>'value')::bigint
                       AND (
                           split_part(component->>'detail','limit=',2)::bigint-
                           (component->>'value')::bigint
                       )*5>=split_part(component->>'detail','limit=',2)::bigint
                )
           )
           OR NOT EXISTS (
               SELECT 1 FROM jsonb_array_elements(candidate.score_components) component
                WHERE component->>'name'='company_capacity'
                  AND component->>'detail' LIKE 'status=available;%'
                  AND (component->>'value')::bigint>=0
                  AND split_part(component->>'detail','limit=',2)::bigint-
                      (component->>'value')::bigint>=2
           )
           OR EXISTS (
               SELECT 1
                 FROM public.company_bead_outbox_operations operation
                WHERE operation.company_id=candidate.company_id
                  AND operation.task_id=candidate.task_id
                  AND operation.operation IN ('claim','close')
                  AND operation.status IN ('prepared','executing','applied','reconciliation_required')
           )
           OR EXISTS (
               SELECT 1
                 FROM (
                     SELECT DISTINCT ON (override_row.task_id)
                            override_row.task_id,override_row.action
                       FROM public.company_flywheel_admission_overrides override_row
                      WHERE override_row.company_id=NEW.company_id
                        AND override_row.action IN ('hold','release')
                        AND NOT EXISTS (
                            SELECT 1 FROM public.company_flywheel_admission_overrides rollback
                             WHERE rollback.company_id=override_row.company_id
                               AND rollback.supersedes_id=override_row.id
                        )
                      ORDER BY override_row.task_id,override_row.ledger_sequence DESC
                 ) effective
                WHERE effective.task_id=candidate.task_id AND effective.action='hold'
           )
       );
    IF unsafe_count<>0 THEN
        RAISE EXCEPTION 'randomized canary contains an excluded candidate';
    END IF;

    -- Recompute the declared safe stratum from authoritative live rows in the
    -- same statement that seals the randomized decision. Sealed score
    -- components remain durable evidence, but are never treated as current
    -- budget, capacity, priority, deadline, capability, or Beads authority.
    SELECT count(*)::integer INTO live_unsafe_count
      FROM public.company_flywheel_selection_slate_candidates candidate
      JOIN public.tasks task
        ON task.company_id=candidate.company_id AND task.id=candidate.task_id
      LEFT JOIN public.company_agents agent
        ON agent.company_id=candidate.company_id
       AND agent.name=candidate.agent_ref AND agent.status='active'
      LEFT JOIN public.company_autonomy_policies policy
        ON policy.company_id=candidate.company_id
      LEFT JOIN LATERAL (
          SELECT correlation.bead_id
            FROM public.bead_task_correlations correlation
           WHERE correlation.company_id=candidate.company_id
             AND correlation.task_id=candidate.task_id
             AND correlation.phase='linked'
           ORDER BY correlation.created_at DESC,correlation.id DESC LIMIT 1
      ) bead ON true
      LEFT JOIN LATERAL (
          SELECT evidence.snapshot_digest,evidence.expires_at
            FROM public.company_flywheel_bead_evidence evidence
           WHERE evidence.company_id=candidate.company_id
             AND evidence.task_id=candidate.task_id
             AND evidence.bead_id=bead.bead_id
           ORDER BY evidence.captured_at DESC,evidence.id DESC LIMIT 1
      ) evidence ON true
     WHERE candidate.company_id=NEW.company_id
       AND candidate.slate_id=NEW.slate_id AND candidate.rank IN (1,2)
       AND (
           task.state<>'open' OR task.requires_human
           OR task.priority>0
           OR (task.due_at IS NOT NULL
               AND task.due_at<=clock_timestamp()+interval '7 days')
           OR EXISTS (
               SELECT 1 FROM jsonb_array_elements(task.capability_refs) ref
                WHERE ref->>'kind'='skill'
           )
           OR task.checked_out_by IS NOT NULL
              AND (task.checked_out_until IS NULL OR task.checked_out_until>=clock_timestamp())
           OR EXISTS (
               SELECT 1 FROM public.agent_runs run
                WHERE run.company_id=task.company_id AND run.task_id=task.id
                  AND run.status='running'
           )
           OR task.blocked_by_task_id IS NOT NULL AND NOT EXISTS (
               SELECT 1 FROM public.tasks blocker
                WHERE blocker.company_id=task.company_id
                  AND blocker.id=task.blocked_by_task_id
                  AND blocker.state IN ('done','closed','cancelled')
           )
           OR EXISTS (
               SELECT 1 FROM public.task_dependencies dependency
               JOIN public.tasks prerequisite
                 ON prerequisite.company_id=dependency.company_id
                AND prerequisite.id=dependency.depends_on_task_id
                WHERE dependency.company_id=task.company_id
                  AND dependency.task_id=task.id
                  AND prerequisite.state NOT IN ('done','closed','cancelled')
           )
           OR bead.bead_id IS NOT NULL AND (
               evidence.snapshot_digest IS NULL
               OR evidence.snapshot_digest IS DISTINCT FROM candidate.evidence_snapshot_digest
               OR evidence.expires_at IS NULL
               OR evidence.expires_at<=clock_timestamp()
           )
           OR policy.company_id IS NULL OR NOT policy.autonomy_enabled OR policy.kill_switch
           OR policy.max_concurrent_runs IS NULL
           OR policy.max_concurrent_runs-(
               SELECT count(*) FROM public.agent_runs run
                WHERE run.company_id=task.company_id AND run.status='running'
           )<2
           OR policy.daily_budget_usd IS NULL OR policy.daily_budget_usd<=0
           OR (
               round(policy.daily_budget_usd*100)-(
                   SELECT COALESCE(round(sum(spend.amount)*100),0)
                     FROM public.spend_events spend
                    WHERE spend.company_id=task.company_id
                      AND spend.created_at>=date_trunc('day',clock_timestamp())
               )
           )*5<round(policy.daily_budget_usd*100)
           OR agent.id IS NULL OR agent.budget_monthly_cents IS NULL
           OR agent.budget_monthly_cents<=0
           OR EXISTS (
               SELECT 1 FROM public.spend_events unresolved
                WHERE unresolved.company_id=task.company_id
                  AND unresolved.company_agent_id IS NULL
                  AND unresolved.agent_ref IS NOT NULL
                  AND btrim(unresolved.agent_ref)<>''
                  AND unresolved.created_at>=date_trunc('month',clock_timestamp())
           )
           OR (
               agent.budget_monthly_cents-(
                   SELECT COALESCE(round(sum(spend.amount)*100),0)
                     FROM public.spend_events spend
                    WHERE spend.company_id=task.company_id
                      AND spend.company_agent_id=agent.id
                      AND spend.created_at>=date_trunc('month',clock_timestamp())
               )
           )*5<agent.budget_monthly_cents
       );
    IF live_unsafe_count<>0 THEN
        RAISE EXCEPTION 'randomized canary left its live safe stratum';
    END IF;

    IF NEW.returned_candidate_count<2
       OR NEW.chosen_rank NOT IN (1,2)
       OR NOT EXISTS (
           SELECT 1
             FROM public.company_flywheel_exploration_propensities propensity
            WHERE propensity.company_id=NEW.company_id
              AND propensity.exploration_decision_id=NEW.id
              AND propensity.rank=1 AND propensity.propensity=0.9
       )
       OR NOT EXISTS (
           SELECT 1
             FROM public.company_flywheel_exploration_propensities propensity
            WHERE propensity.company_id=NEW.company_id
              AND propensity.exploration_decision_id=NEW.id
              AND propensity.rank=2 AND propensity.propensity=0.1
       )
       OR EXISTS (
           SELECT 1
             FROM public.company_flywheel_exploration_propensities propensity
            WHERE propensity.company_id=NEW.company_id
              AND propensity.exploration_decision_id=NEW.id
              AND propensity.rank>2 AND propensity.propensity<>0
       ) THEN
        RAISE EXCEPTION 'randomized canary propensities must be exact 0.9/0.1';
    END IF;

    rng_binding := 'hsm.flywheel.sha256-counter-v2'
        || E'\ncompany_id=' || NEW.company_id::text
        || E'\nslate_context_digest=' || expected_slate_digest
        || E'\npolicy_hash=' || NEW.policy_hash
        || E'\nseed=' || NEW.rng_seed
        || E'\ncandidates=' || candidate_identity;
    rng_hash := sha256(convert_to(rng_binding,'UTF8'));
    rng_counter :=
          get_byte(rng_hash,0)::numeric * 281474976710656::numeric
        + get_byte(rng_hash,1)::numeric *   1099511627776::numeric
        + get_byte(rng_hash,2)::numeric *      4294967296::numeric
        + get_byte(rng_hash,3)::numeric *        16777216::numeric
        + get_byte(rng_hash,4)::numeric *           65536::numeric
        + get_byte(rng_hash,5)::numeric *             256::numeric
        + get_byte(rng_hash,6)::numeric;
    expected_rng_draw := div(
        rng_counter * 1000000000000000000::numeric,
        72057594037927936::numeric
    ) / 1000000000000000000::numeric;
    expected_rank := CASE WHEN expected_rng_draw<0.9 THEN 1 ELSE 2 END;
    IF NEW.rng_draw IS DISTINCT FROM expected_rng_draw
       OR NEW.chosen_rank IS DISTINCT FROM expected_rank THEN
        RAISE EXCEPTION 'randomized canary draw is not reproducible or selected the wrong bucket';
    END IF;

    SELECT count(*) INTO selection_count
      FROM public.company_flywheel_selection_decisions decision
     WHERE decision.company_id=NEW.company_id
       AND decision.created_at>=control.created_at;
    SELECT count(*) INTO prior_canary_count
      FROM public.company_flywheel_exploration_decisions decision
     WHERE decision.company_id=NEW.company_id
       AND decision.assignment_mode='randomized_canary'
       AND decision.created_at>=control.created_at;
    IF (NEW.policy_snapshot->>'selection_count_after')::bigint IS DISTINCT FROM selection_count
       OR (NEW.policy_snapshot->>'canary_count_after')::bigint IS DISTINCT FROM prior_canary_count+1
       OR (prior_canary_count+1)*10000 > selection_count*control.blast_radius_bps THEN
        RAISE EXCEPTION 'randomized canary exceeds its transactional blast radius';
    END IF;

    RETURN NEW;
END $$;

CREATE TRIGGER company_flywheel_exploration_canary_validate
BEFORE INSERT ON company_flywheel_exploration_decisions
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_exploration_canary_validate();

-- Re-attest every authority input at the trusted external-effect boundary.
-- The function is SECURITY DEFINER so the executor role does not gain raw read
-- access to principal tokens, budgets, capabilities, or canary policy tables.
CREATE OR REPLACE FUNCTION public.company_flywheel_recheck_canary_claim_execution(
    p_company_id UUID,
    p_operation_id UUID
) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    binding RECORD;
    task_row RECORD;
    agent_row RECORD;
    policy_row RECORD;
    control_row RECORD;
    evidence_row RECORD;
    occupied_other_tasks BIGINT;
    daily_spend_cents BIGINT;
    agent_spend_cents BIGINT;
BEGIN
    SELECT operation.task_id,operation.bead_id,operation.created_by,
           operation.operation,operation.status,
           handoff.decision_id,handoff.claim_principal_token_id,
           handoff.claim_principal_id,
           decision.task_id AS decision_task_id,decision.agent_ref,
           decision.company_agent_id,decision.recommendation,
           exploration.id AS exploration_id,exploration.chosen_task_id,
           exploration.policy_snapshot,exploration.expires_at
      INTO binding
      FROM public.company_bead_outbox_operations operation
      JOIN public.company_flywheel_claim_handoffs handoff
        ON handoff.company_id=operation.company_id
       AND handoff.operation_id=operation.id
      JOIN public.company_flywheel_selection_decisions decision
        ON decision.company_id=handoff.company_id
       AND decision.id=handoff.decision_id
      JOIN public.company_flywheel_exploration_decisions exploration
        ON exploration.company_id=decision.company_id
       AND exploration.selection_decision_id=decision.id
       AND exploration.assignment_mode='randomized_canary'
     WHERE operation.company_id=p_company_id AND operation.id=p_operation_id
     ORDER BY exploration.created_at DESC,exploration.id DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    -- Exact begin replay creates no new external authority; the core validates
    -- its execution key and executor identity against the existing attempt.
    IF binding.status<>'prepared' THEN
        RETURN;
    END IF;
    IF binding.operation<>'claim' OR binding.claim_principal_token_id IS NULL
       OR binding.claim_principal_id IS NULL
       OR binding.task_id IS DISTINCT FROM binding.decision_task_id
       OR binding.task_id IS DISTINCT FROM binding.chosen_task_id
       OR binding.company_agent_id IS DISTINCT FROM binding.claim_principal_id
       OR binding.agent_ref IS DISTINCT FROM binding.created_by
       OR binding.expires_at<=clock_timestamp()
       OR NULLIF(btrim(binding.recommendation->'bead_evidence'->>'bead_id'),'')
            IS DISTINCT FROM binding.bead_id THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary claim execution binding is stale or incomplete';
    END IF;

    -- Match canonical admission's UUID-ordered current/predecessor lock scope
    -- before taking policy, identity, evidence, or outbox locks.
    PERFORM locked.id
      FROM public.tasks locked
      JOIN (
          SELECT current_task.id
            FROM public.tasks current_task
           WHERE current_task.id=binding.task_id
             AND current_task.company_id=p_company_id
          UNION
          SELECT current_task.blocked_by_task_id
            FROM public.tasks current_task
           WHERE current_task.id=binding.task_id
             AND current_task.company_id=p_company_id
             AND current_task.blocked_by_task_id IS NOT NULL
          UNION
          SELECT dependency.depends_on_task_id
            FROM public.task_dependencies dependency
           WHERE dependency.task_id=binding.task_id
             AND dependency.company_id=p_company_id
      ) scope ON scope.id=locked.id
     WHERE locked.company_id=p_company_id
     ORDER BY locked.id
     FOR UPDATE OF locked;

    SELECT task.* INTO STRICT task_row
      FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=binding.task_id;

    IF task_row.state<>'open' OR task_row.requires_human OR task_row.priority>0
       OR (task_row.due_at IS NOT NULL
           AND task_row.due_at<=clock_timestamp()+interval '7 days')
       OR (task_row.checked_out_by IS NOT NULL
           AND (task_row.checked_out_until IS NULL
                OR task_row.checked_out_until>=clock_timestamp()))
           OR EXISTS (
           SELECT 1 FROM jsonb_array_elements(task_row.capability_refs) ref
            WHERE lower(COALESCE(ref->>'kind','skill'))='skill'
       ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary claim execution left its task safety stratum';
    END IF;

    IF EXISTS (
        SELECT 1 FROM public.agent_runs run
         WHERE run.company_id=p_company_id AND run.task_id=binding.task_id
           AND run.status='running'
    ) OR EXISTS (
        SELECT 1 FROM public.company_bead_outbox_operations operation
         WHERE operation.company_id=p_company_id
           AND operation.task_id=binding.task_id
           AND operation.id<>p_operation_id
           AND operation.operation IN ('claim','close')
           AND operation.status IN ('prepared','executing','applied','reconciliation_required')
    ) OR EXISTS (
        SELECT 1
          FROM (
              SELECT DISTINCT ON (override_row.task_id)
                     override_row.task_id,override_row.action
                FROM public.company_flywheel_admission_overrides override_row
               WHERE override_row.company_id=p_company_id
                 AND override_row.action IN ('hold','release')
                 AND NOT EXISTS (
                     SELECT 1 FROM public.company_flywheel_admission_overrides rollback
                      WHERE rollback.company_id=override_row.company_id
                        AND rollback.supersedes_id=override_row.id
                 )
               ORDER BY override_row.task_id,override_row.ledger_sequence DESC
          ) effective
         WHERE effective.task_id=binding.task_id AND effective.action='hold'
    ) OR (
        task_row.blocked_by_task_id IS NOT NULL AND NOT EXISTS (
            SELECT 1 FROM public.tasks blocker
             WHERE blocker.company_id=p_company_id
               AND blocker.id=task_row.blocked_by_task_id
               AND blocker.state IN ('done','closed','cancelled')
        )
    ) OR EXISTS (
        SELECT 1 FROM public.task_dependencies dependency
        JOIN public.tasks prerequisite
          ON prerequisite.company_id=dependency.company_id
         AND prerequisite.id=dependency.depends_on_task_id
         WHERE dependency.company_id=p_company_id
           AND dependency.task_id=binding.task_id
           AND prerequisite.state NOT IN ('done','closed','cancelled')
    ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary claim execution is no longer canonically ready';
    END IF;

    PERFORM 1
      FROM public.company_principal_tokens token
      JOIN public.company_agents agent
        ON agent.company_id=token.company_id AND agent.id=token.principal_id
     WHERE token.company_id=p_company_id
       AND token.id=binding.claim_principal_token_id
       AND token.principal_id=binding.claim_principal_id
       AND token.principal_kind='company_agent' AND token.status='active'
       AND (token.expires_at IS NULL OR token.expires_at>clock_timestamp())
       AND agent.status='active' AND agent.name=binding.created_by
     FOR SHARE OF token,agent;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='randomized canary claim principal is no longer authorized';
    END IF;

    -- Fail closed on every required executable capability kind, then preserve
    -- the selected agent's exact required-skill subset check.
    IF EXISTS (
        SELECT 1
          FROM jsonb_array_elements(task_row.capability_refs) ref
         WHERE lower(COALESCE(ref->>'role','required'))
                   NOT IN ('optional','advisory','related')
           AND lower(COALESCE(ref->>'kind','skill'))
                   IN ('skill','tool','agent','sop','pack')
           AND NULLIF(btrim(ref->>'ref'),'') IS NOT NULL
           AND NOT CASE lower(COALESCE(ref->>'kind','skill'))
               WHEN 'skill' THEN
                   EXISTS (SELECT 1 FROM public.company_skills skill
                            WHERE skill.company_id=p_company_id
                              AND lower(skill.slug)=lower(btrim(ref->>'ref')))
                   OR EXISTS (
                       SELECT 1 FROM public.company_agents catalog_agent
                        WHERE catalog_agent.company_id=p_company_id
                          AND catalog_agent.status='active'
                          AND (
                              EXISTS (
                                  SELECT 1 FROM unnest(string_to_array(
                                      COALESCE(catalog_agent.capabilities,''),',')) item
                                   WHERE lower(btrim(item))=lower(btrim(ref->>'ref'))
                              ) OR EXISTS (
                                  SELECT 1 FROM jsonb_array_elements_text(
                                      CASE WHEN jsonb_typeof(
                                          catalog_agent.adapter_config->'paperclip'->'skills'
                                      )='array' THEN
                                          catalog_agent.adapter_config->'paperclip'->'skills'
                                      ELSE '[]'::jsonb END
                                  ) item
                                   WHERE lower(btrim(item))=lower(btrim(ref->>'ref'))
                              )
                          )
                   )
               WHEN 'tool' THEN EXISTS (
                   SELECT 1 FROM public.company_tool_catalog tool
                    WHERE tool.company_id=p_company_id AND tool.active
                      AND lower(tool.tool_key)=lower(btrim(ref->>'ref'))
               )
               WHEN 'agent' THEN EXISTS (
                   SELECT 1 FROM public.company_agents required_agent
                    WHERE required_agent.company_id=p_company_id
                      AND required_agent.status='active'
                      AND (lower(required_agent.name)=lower(btrim(ref->>'ref'))
                           OR required_agent.id::text=btrim(ref->>'ref'))
               )
               WHEN 'sop' THEN EXISTS (
                   SELECT 1 FROM public.company_routines routine
                    WHERE routine.company_id=p_company_id AND routine.status='active'
                      AND (lower(routine.slug)=lower(btrim(ref->>'ref'))
                           OR routine.id::text=btrim(ref->>'ref'))
               )
               WHEN 'pack' THEN lower(btrim(ref->>'ref')) IN (
                   'email_ops','support_triage','finance_ops',
                   'growth_campaigns','fulfillment_recovery'
               )
               ELSE true
           END
    ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary claim required capability is unresolved';
    END IF;

    IF NOT EXISTS (
        SELECT 1 FROM public.bead_task_correlations correlation
         WHERE correlation.company_id=p_company_id
           AND correlation.task_id=binding.task_id
           AND correlation.bead_id=binding.bead_id
           AND correlation.phase='linked'
    ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary claim Bead link is no longer authoritative';
    END IF;

    PERFORM pg_advisory_xact_lock(hashtext(p_company_id::text),hashtext(binding.bead_id));
    SELECT evidence.* INTO evidence_row
      FROM public.company_flywheel_bead_evidence evidence
     WHERE evidence.company_id=p_company_id
       AND evidence.task_id=binding.task_id
       AND evidence.bead_id=binding.bead_id
     ORDER BY evidence.captured_at DESC,evidence.id DESC
     LIMIT 1
     FOR SHARE;
    IF NOT FOUND OR evidence_row.expires_at<=clock_timestamp()
       OR evidence_row.gate_summary->>'all_required_passed'<>'true'
       OR COALESCE((evidence_row.gate_summary->>'critical')::bigint,-1)<>0
       OR evidence_row.snapshot_digest IS DISTINCT FROM
          binding.recommendation->'bead_evidence'->>'snapshot_digest' THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary claim Beads evidence is stale';
    END IF;

    SELECT policy.* INTO policy_row
      FROM public.company_autonomy_policies policy
     WHERE policy.company_id=p_company_id
     FOR UPDATE;
    IF NOT FOUND OR NOT policy_row.autonomy_enabled OR policy_row.kill_switch
       OR policy_row.max_concurrent_runs IS NULL
       OR policy_row.daily_budget_usd IS NULL OR policy_row.daily_budget_usd<=0 THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary claim autonomy policy is unsafe';
    END IF;

    SELECT count(DISTINCT occupied.task_id)::bigint INTO occupied_other_tasks
      FROM (
          SELECT run.task_id
            FROM public.agent_runs run
           WHERE run.company_id=p_company_id AND run.status='running'
             AND run.task_id IS NOT NULL AND run.task_id<>binding.task_id
             AND run.external_system IN ('hsm','hsm_auto','external_adapter')
             AND COALESCE(run.meta->>'task_lifecycle_authority','canonical')<>'none'
          UNION
          SELECT operation.task_id
            FROM public.company_bead_outbox_operations operation
            JOIN public.tasks occupied_task
              ON occupied_task.company_id=operation.company_id
             AND occupied_task.id=operation.task_id
           WHERE operation.company_id=p_company_id
             AND operation.operation='claim'
             AND operation.task_id<>binding.task_id
             AND occupied_task.state='open'
             AND operation.status IN ('prepared','executing','applied','reconciliation_required')
      ) occupied;
    IF policy_row.max_concurrent_runs-occupied_other_tasks<2 THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary claim reached the capacity edge';
    END IF;

    SELECT COALESCE(round(sum(spend.amount)*100),0)::bigint INTO daily_spend_cents
      FROM public.spend_events spend
     WHERE spend.company_id=p_company_id
       AND spend.created_at>=date_trunc('day',clock_timestamp());
    IF (round(policy_row.daily_budget_usd*100)::bigint-daily_spend_cents)*5
          <round(policy_row.daily_budget_usd*100)::bigint THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary claim reached the company budget edge';
    END IF;

    SELECT agent.capabilities,agent.adapter_config,agent.budget_monthly_cents
      INTO STRICT agent_row
      FROM public.company_agents agent
     WHERE agent.company_id=p_company_id
       AND agent.id=binding.claim_principal_id
       AND agent.status='active'
     FOR SHARE;
    IF agent_row.budget_monthly_cents IS NULL OR agent_row.budget_monthly_cents<=0
       OR EXISTS (
           SELECT 1 FROM public.spend_events unresolved
            WHERE unresolved.company_id=p_company_id
              AND unresolved.company_agent_id IS NULL
              AND unresolved.agent_ref IS NOT NULL
              AND btrim(unresolved.agent_ref)<>''
              AND unresolved.created_at>=date_trunc('month',clock_timestamp())
       ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary claim agent budget identity is unsafe';
    END IF;
    SELECT COALESCE(round(sum(spend.amount)*100),0)::bigint INTO agent_spend_cents
      FROM public.spend_events spend
     WHERE spend.company_id=p_company_id
       AND spend.company_agent_id=binding.claim_principal_id
       AND spend.created_at>=date_trunc('month',clock_timestamp());
    IF (agent_row.budget_monthly_cents::bigint-agent_spend_cents)*5
          <agent_row.budget_monthly_cents::bigint THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary claim reached the agent budget edge';
    END IF;

    SELECT control.* INTO control_row
      FROM public.company_flywheel_exploration_canary_controls control
     WHERE control.company_id=p_company_id
       AND control.policy_version='hsm.flywheel.near-tie-canary.v1'
     ORDER BY control.ledger_sequence DESC
     LIMIT 1
     FOR SHARE;
    IF NOT FOUND OR control_row.action<>'approve'
       OR control_row.approval_expires_at<=clock_timestamp()
       OR binding.policy_snapshot->>'control_id' IS DISTINCT FROM control_row.id::text THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary claim control is revoked, expired, or superseded';
    END IF;
END $$;

-- Keep the existing executor state machine as an uncallable core and place the
-- current-authority recheck in front of it. The wrapper and core run in one
-- transaction, so no task/policy/token/evidence change can cross the boundary.
ALTER FUNCTION public.company_executor_begin_outbox(UUID,UUID,TEXT,TEXT,TEXT)
    RENAME TO company_executor_begin_outbox_core;
REVOKE ALL ON FUNCTION public.company_executor_begin_outbox_core(
    UUID,UUID,TEXT,TEXT,TEXT
) FROM PUBLIC,hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,
       hsm_company_readonly;

CREATE OR REPLACE FUNCTION public.company_executor_begin_outbox(
    p_company_id UUID,p_operation_id UUID,p_execution_key TEXT,
    p_executor_identity TEXT,p_executor_version TEXT
) RETURNS TABLE(attempt_id UUID,created BOOLEAN)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.flywheel.near-tie-canary.v1'),
        hashtext(p_company_id::text)
    );
    -- Spend writers take budget before their task foreign-key lock.  Match
    -- that order before the recheck takes task rows, so execution and spend
    -- serialize without a task -> budget / budget -> task deadlock cycle.
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.company-budget.v1'),hashtext(p_company_id::text)
    );
    PERFORM public.company_flywheel_recheck_canary_claim_execution(
        p_company_id,p_operation_id
    );
    RETURN QUERY
    SELECT core.attempt_id,core.created
      FROM public.company_executor_begin_outbox_core(
          p_company_id,p_operation_id,p_execution_key,
          p_executor_identity,p_executor_version
      ) core;
END $$;

ALTER TABLE company_flywheel_exploration_canary_controls ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_flywheel_exploration_canary_controls
    USING (company_id=app_current_company_id())
    WITH CHECK (company_id=app_current_company_id());

REVOKE ALL ON company_flywheel_exploration_canary_controls FROM PUBLIC;
REVOKE ALL ON company_flywheel_canary_admin_authorities FROM PUBLIC,
    hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,
    hsm_company_readonly;
REVOKE ALL ON FUNCTION public.company_flywheel_canary_controls_validate() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_flywheel_canary_controls_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_spend_budget_lock() FROM PUBLIC,
    hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,
    hsm_company_readonly;
REVOKE ALL ON FUNCTION public.company_flywheel_canary_dependency_guard() FROM PUBLIC,
    hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,
    hsm_company_readonly;
REVOKE ALL ON FUNCTION public.company_apply_flywheel_canary_control(
    UUID,TEXT,TEXT,TEXT,BIGINT,SMALLINT,TIMESTAMPTZ
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_flywheel_exploration_canary_validate() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_bind_flywheel_claim_handoff(
    UUID,UUID,UUID,TEXT,TEXT,UUID
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_flywheel_recheck_canary_claim_execution(
    UUID,UUID
) FROM PUBLIC,hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,
       hsm_company_readonly;
REVOKE ALL ON FUNCTION public.company_executor_begin_outbox(
    UUID,UUID,TEXT,TEXT,TEXT
) FROM PUBLIC,hsm_company_runtime,hsm_company_reconciler,hsm_company_readonly;
REVOKE INSERT,UPDATE,DELETE ON company_flywheel_exploration_canary_controls
    FROM hsm_company_runtime;
REVOKE INSERT,UPDATE,DELETE ON company_flywheel_claim_handoffs
    FROM hsm_company_runtime;
REVOKE ALL ON SEQUENCE company_flywheel_canary_control_seq
    FROM PUBLIC,hsm_company_runtime;
GRANT SELECT ON company_flywheel_exploration_canary_controls TO hsm_company_runtime;
GRANT SELECT ON company_flywheel_exploration_canary_controls TO hsm_company_readonly;
GRANT EXECUTE ON FUNCTION public.company_apply_flywheel_canary_control(
    UUID,TEXT,TEXT,TEXT,BIGINT,SMALLINT,TIMESTAMPTZ
) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION public.company_bind_flywheel_claim_handoff(
    UUID,UUID,UUID,TEXT,TEXT,UUID
) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION public.company_executor_begin_outbox(
    UUID,UUID,TEXT,TEXT,TEXT
) TO hsm_company_executor;

COMMENT ON TABLE company_flywheel_exploration_canary_controls IS
    'Append-only owner/admin approval and synchronous revocation ledger for the default-off task-choice near-tie canary.';
COMMENT ON TABLE company_flywheel_canary_admin_authorities IS
    'Migration-authority-sealed owner/admin bearer identities allowed to control the near-tie canary; runtime identities cannot self-enroll.';
