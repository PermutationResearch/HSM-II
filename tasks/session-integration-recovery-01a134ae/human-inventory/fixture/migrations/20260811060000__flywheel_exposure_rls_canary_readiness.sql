-- Close the remaining Flywheel evidence-boundary gaps without rewriting
-- historical rows. Exposure snapshots are tenant data, approvals must carry
-- independent review/calibration lineage, and promotion evidence has only the
-- preregistered seven- and thirty-day forms.

ALTER TABLE company_flywheel_selection_slates ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_flywheel_selection_slates_company_isolation
    ON company_flywheel_selection_slates;
CREATE POLICY company_flywheel_selection_slates_company_isolation
    ON company_flywheel_selection_slates
    USING (company_id=app_current_company_id())
    WITH CHECK (company_id=app_current_company_id());

ALTER TABLE company_flywheel_selection_slate_candidates ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_flywheel_selection_slate_candidates_company_isolation
    ON company_flywheel_selection_slate_candidates;
CREATE POLICY company_flywheel_selection_slate_candidates_company_isolation
    ON company_flywheel_selection_slate_candidates
    USING (company_id=app_current_company_id())
    WITH CHECK (company_id=app_current_company_id());

REVOKE ALL ON company_flywheel_selection_slates,
    company_flywheel_selection_slate_candidates FROM PUBLIC;
GRANT SELECT,INSERT ON company_flywheel_selection_slates,
    company_flywheel_selection_slate_candidates TO hsm_company_runtime;
GRANT SELECT ON company_flywheel_selection_slates,
    company_flywheel_selection_slate_candidates TO hsm_company_readonly;
REVOKE UPDATE,DELETE ON company_flywheel_selection_slates,
    company_flywheel_selection_slate_candidates FROM hsm_company_runtime;

-- Existing historical assessments are retained, but every new assessment is
-- constrained to the two declared observation windows. NOT VALID preserves
-- append-only history while still enforcing the contract for new writes.
ALTER TABLE company_flywheel_promotion_assessments
    ADD CONSTRAINT flywheel_promotion_assessment_window_form_chk
    CHECK (extract(epoch FROM evidence_window_end-evidence_window_start)
           IN (604800,2592000)) NOT VALID;

-- A canary approval is not complete merely because an owner supplied a token.
-- It must point at the exact published review artifact and an eligible,
-- artifact-bound calibration candidate authored by somebody other than the
-- approving operator. Nullable columns preserve old append-only history; the
-- trigger below makes all new approvals fail closed without both bindings.
ALTER TABLE company_flywheel_exploration_canary_controls
    ADD COLUMN review_artifact_id UUID,
    ADD COLUMN calibration_candidate_id UUID;

ALTER TABLE company_flywheel_exploration_canary_controls
    ADD CONSTRAINT flywheel_canary_control_review_artifact_fk
        FOREIGN KEY (company_id,review_artifact_id)
        REFERENCES company_vcs_review_artifacts(company_id,id)
        ON DELETE RESTRICT,
    ADD CONSTRAINT flywheel_canary_control_calibration_candidate_fk
        FOREIGN KEY (company_id,calibration_candidate_id)
        REFERENCES company_review_policy_candidates(company_id,id)
        ON DELETE RESTRICT,
    ADD CONSTRAINT flywheel_canary_control_readiness_shape_chk
        CHECK (
            (action='approve'
             AND review_artifact_id IS NOT NULL
             AND calibration_candidate_id IS NOT NULL)
            OR
            (action='revoke'
             AND review_artifact_id IS NULL
             AND calibration_candidate_id IS NULL)
        ) NOT VALID;

CREATE OR REPLACE FUNCTION public.company_flywheel_canary_readiness_exists(
    p_company_id UUID,p_review_artifact_id UUID,p_calibration_candidate_id UUID,
    p_approving_actor TEXT
) RETURNS BOOLEAN
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
SELECT EXISTS (
    SELECT 1
      FROM public.company_review_policy_candidates candidate
      JOIN public.company_vcs_review_artifacts artifact
        ON artifact.company_id=candidate.company_id
       AND artifact.id=candidate.review_artifact_id
      JOIN public.company_vcs_broker_publications publication
        ON publication.company_id=artifact.company_id
       AND publication.request_id=artifact.publication_request_id
     WHERE candidate.company_id=p_company_id
       AND candidate.id=p_calibration_candidate_id
       AND candidate.review_artifact_id=p_review_artifact_id
       AND candidate.eligible
       AND candidate.created_by IS DISTINCT FROM btrim(p_approving_actor)
       AND publication.task_id=candidate.task_id
       AND publication.run_id=candidate.run_id
       AND artifact.patch_digest=candidate.patch_digest
       AND publication.state IN ('published','completed')
);
$$;

-- Bind the receipt payload and the readiness lineage at the storage boundary.
-- This trigger also protects direct callers of the SECURITY DEFINER procedure.
CREATE OR REPLACE FUNCTION public.company_flywheel_canary_readiness_guard()
RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE receipt_payload JSONB;
BEGIN
    IF NEW.action='approve' THEN
        IF NOT public.company_flywheel_canary_readiness_exists(
            NEW.company_id,NEW.review_artifact_id,NEW.calibration_candidate_id,NEW.actor
        ) THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='canary approval requires an independent published review and eligible calibration candidate';
        END IF;
    ELSIF NEW.review_artifact_id IS NOT NULL
       OR NEW.calibration_candidate_id IS NOT NULL THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='canary revocation cannot carry readiness lineage';
    END IF;

    SELECT event.payload INTO receipt_payload
      FROM public.governance_events event
     WHERE event.company_id=NEW.company_id AND event.id=NEW.receipt_id;
    IF receipt_payload->>'review_artifact_id' IS DISTINCT FROM NEW.review_artifact_id::text
       OR receipt_payload->>'calibration_candidate_id'
            IS DISTINCT FROM NEW.calibration_candidate_id::text THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='canary receipt does not bind review and calibration readiness';
    END IF;
    RETURN NEW;
END $$;

DROP TRIGGER IF EXISTS company_flywheel_canary_readiness_guard
    ON company_flywheel_exploration_canary_controls;
CREATE TRIGGER company_flywheel_canary_readiness_guard
BEFORE INSERT ON company_flywheel_exploration_canary_controls
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_canary_readiness_guard();

-- A historical unbound approval cannot be used to create new randomized
-- evidence after this migration. Existing append-only history remains intact.
CREATE OR REPLACE FUNCTION public.company_flywheel_canary_decision_readiness_guard()
RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE control public.company_flywheel_exploration_canary_controls%ROWTYPE;
BEGIN
    IF NEW.assignment_mode<>'randomized_canary' THEN RETURN NEW; END IF;
    SELECT * INTO control
      FROM public.company_flywheel_exploration_canary_controls row
     WHERE row.company_id=NEW.company_id
       AND row.policy_version='hsm.flywheel.near-tie-canary.v1'
     ORDER BY row.ledger_sequence DESC LIMIT 1;
    IF NOT FOUND OR control.action<>'approve'
       OR NOT public.company_flywheel_canary_readiness_exists(
           NEW.company_id,control.review_artifact_id,
           control.calibration_candidate_id,control.actor)
       OR NEW.policy_snapshot->>'review_artifact_id'
            IS DISTINCT FROM control.review_artifact_id::text
       OR NEW.policy_snapshot->>'calibration_candidate_id'
            IS DISTINCT FROM control.calibration_candidate_id::text THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='randomized canary lacks current independent review and calibration readiness';
    END IF;
    RETURN NEW;
END $$;

DROP TRIGGER IF EXISTS company_flywheel_canary_decision_readiness_guard
    ON company_flywheel_exploration_decisions;
CREATE TRIGGER company_flywheel_canary_decision_readiness_guard
BEFORE INSERT ON company_flywheel_exploration_decisions
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_canary_decision_readiness_guard();

-- Replace the old control procedure so the runtime cannot omit readiness
-- lineage by calling a legacy seven-argument overload.
DROP FUNCTION IF EXISTS public.company_apply_flywheel_canary_control(
    UUID,TEXT,TEXT,TEXT,BIGINT,SMALLINT,TIMESTAMPTZ
);
CREATE OR REPLACE FUNCTION public.company_apply_flywheel_canary_control(
    p_company_id UUID,
    p_principal_token TEXT,
    p_action TEXT,
    p_reason TEXT,
    p_max_score_gap BIGINT,
    p_blast_radius_bps SMALLINT,
    p_approval_expires_at TIMESTAMPTZ,
    p_review_artifact_id UUID,
    p_calibration_candidate_id UUID
) RETURNS public.company_flywheel_exploration_canary_controls
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public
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
    IF p_action='approve' THEN
        IF p_max_score_gap NOT BETWEEN 0 AND 100
           OR p_blast_radius_bps NOT BETWEEN 100 AND 500
           OR p_approval_expires_at<=control_created_at
           OR p_approval_expires_at>control_created_at+interval '7 days' THEN
            RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid bounded canary approval';
        END IF;
        IF NOT public.company_flywheel_canary_readiness_exists(
            p_company_id,p_review_artifact_id,p_calibration_candidate_id,authenticated_actor
        ) THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='canary approval requires an independent published review and eligible calibration candidate';
        END IF;
        supersedes_id := NULL;
    ELSE
        IF p_max_score_gap IS NOT NULL OR p_blast_radius_bps IS NOT NULL
           OR p_approval_expires_at IS NOT NULL
           OR p_review_artifact_id IS NOT NULL
           OR p_calibration_candidate_id IS NOT NULL THEN
            RAISE EXCEPTION USING ERRCODE='22023',
                MESSAGE='revocation cannot carry approval or readiness bounds';
        END IF;
        supersedes_id := latest.id;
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
    ELSE
        IF NOT FOUND OR latest.action<>'approve'
           OR latest.approval_expires_at<=control_created_at THEN
            RAISE EXCEPTION USING ERRCODE='23505',MESSAGE='no active canary approval exists to revoke';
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
        'review_artifact_id',p_review_artifact_id,
        'calibration_candidate_id',p_calibration_candidate_id,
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
        blast_radius_bps,approval_expires_at,review_artifact_id,
        calibration_candidate_id,reason,actor,receipt_id,
        ledger_sequence,created_at
    ) VALUES(
        control_id,p_company_id,'hsm.flywheel.near-tie-canary.v1',p_action,
        supersedes_id,p_max_score_gap,p_blast_radius_bps,p_approval_expires_at,
        p_review_artifact_id,p_calibration_candidate_id,p_reason,authenticated_actor,
        receipt_id,control_sequence,control_created_at
    ) RETURNING * INTO control;
    UPDATE public.company_principal_tokens
       SET last_used_at=control_created_at
     WHERE company_id=p_company_id AND id=token_id;
    RETURN control;
END $$;

REVOKE ALL ON FUNCTION public.company_apply_flywheel_canary_control(
    UUID,TEXT,TEXT,TEXT,BIGINT,SMALLINT,TIMESTAMPTZ,UUID,UUID
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_apply_flywheel_canary_control(
    UUID,TEXT,TEXT,TEXT,BIGINT,SMALLINT,TIMESTAMPTZ,UUID,UUID
) TO hsm_company_runtime;

COMMENT ON COLUMN company_flywheel_exploration_canary_controls.review_artifact_id IS
    'Exact published independent review artifact required before a new canary approval can become effective.';
COMMENT ON COLUMN company_flywheel_exploration_canary_controls.calibration_candidate_id IS
    'Eligible artifact-bound calibration candidate that makes canary readiness executable rather than prose.';
