-- Immutable propensity-bearing evidence for governed Flywheel exploration.
--
-- Exploration remains shadow-only. These relations bind policy/context/RNG
-- evidence to an already-authored advisory selection decision and cannot
-- grant a claim, lease, admission, task transition, or promotion.

ALTER TABLE company_flywheel_selection_slates
    DROP CONSTRAINT company_flywheel_selection_slates_count_chk;
ALTER TABLE company_flywheel_selection_slates
    ADD COLUMN truncated BOOLEAN NOT NULL DEFAULT false,
    ADD COLUMN truncation_rule JSONB NOT NULL DEFAULT '{"kind":"complete_eligible_slate"}'::jsonb,
    ADD CONSTRAINT company_flywheel_selection_slates_count_chk CHECK (
        returned_candidate_count BETWEEN 1 AND 50
        AND eligible_candidate_count >= returned_candidate_count
        AND truncated = (eligible_candidate_count > returned_candidate_count)
    ),
    ADD CONSTRAINT company_flywheel_selection_slates_truncation_rule_chk CHECK (
        jsonb_typeof(truncation_rule)='object'
        AND (
            (NOT truncated
             AND (truncation_rule->>'kind') IS NOT DISTINCT FROM 'complete_eligible_slate')
            OR
            (truncated
             AND (truncation_rule->>'kind') IS NOT DISTINCT FROM 'top_k_score_desc_task_id_asc'
             AND ((truncation_rule->>'limit')::integer)
                 IS NOT DISTINCT FROM returned_candidate_count::integer
             AND ((truncation_rule->>'eligible_total')::integer)
                 IS NOT DISTINCT FROM eligible_candidate_count
             AND ((truncation_rule->>'omitted_count')::integer)
                 IS NOT DISTINCT FROM eligible_candidate_count-returned_candidate_count)
        )
    );

-- The original slate seal functions predate the runtime role's TEMP-table
-- privilege and resolved their evidence relations through the caller's
-- search_path. Replace them in place before extending the evidence chain.
CREATE OR REPLACE FUNCTION public.company_flywheel_slate_candidates_reject_sealed_insert()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM pg_advisory_xact_lock(
        hashtext(NEW.company_id::text),
        hashtext(NEW.slate_id::text)
    );
    IF EXISTS (
        SELECT 1 FROM public.company_flywheel_selection_slates slate
         WHERE slate.company_id=NEW.company_id AND slate.id=NEW.slate_id
    ) THEN
        RAISE EXCEPTION 'company_flywheel_selection_slate_candidates slate is sealed';
    END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION public.company_flywheel_selection_slates_validate_and_seal()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    actual_count INTEGER;
    actual_selected_count INTEGER;
    actual_selected_task UUID;
    actual_selected_rank SMALLINT;
    actual_min_rank SMALLINT;
    actual_max_rank SMALLINT;
    inconsistent_count INTEGER;
BEGIN
    PERFORM pg_advisory_xact_lock(
        hashtext(NEW.company_id::text),
        hashtext(NEW.id::text)
    );
    SELECT count(*)::integer,
           count(*) FILTER (WHERE selected)::integer,
           (array_agg(task_id ORDER BY rank) FILTER (WHERE selected))[1],
           min(rank) FILTER (WHERE selected),
           min(rank),
           max(rank)
      INTO actual_count,actual_selected_count,actual_selected_task,actual_selected_rank,
           actual_min_rank,actual_max_rank
      FROM public.company_flywheel_selection_slate_candidates candidate
     WHERE candidate.company_id=NEW.company_id AND candidate.slate_id=NEW.id;

    SELECT count(*)::integer INTO inconsistent_count
      FROM public.company_flywheel_selection_slate_candidates candidate
     WHERE candidate.company_id=NEW.company_id AND candidate.slate_id=NEW.id
       AND (candidate.selector_version <> NEW.selector_version
            OR candidate.evaluated_at <> NEW.evaluated_at
            OR NOT candidate.advisory_only);

    IF actual_count <> NEW.returned_candidate_count
       OR actual_min_rank IS DISTINCT FROM 1
       OR actual_max_rank IS DISTINCT FROM NEW.returned_candidate_count
       OR actual_selected_count <> 1
       OR actual_selected_task IS DISTINCT FROM NEW.selected_task_id
       OR actual_selected_rank IS DISTINCT FROM NEW.selected_rank
       OR inconsistent_count <> 0 THEN
        RAISE EXCEPTION 'invalid or incomplete company_flywheel_selection_slates snapshot';
    END IF;
    RETURN NEW;
END $$;

CREATE TABLE company_flywheel_exploration_decisions (
    id                          UUID PRIMARY KEY,
    company_id                  UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    selection_decision_id       UUID NOT NULL,
    slate_id                    UUID NOT NULL,
    chosen_task_id              UUID NOT NULL,
    chosen_rank                 SMALLINT NOT NULL,
    policy_version              TEXT NOT NULL,
    feature_schema_version      TEXT NOT NULL,
    action_identity_version     TEXT NOT NULL,
    policy_snapshot             JSONB NOT NULL,
    policy_canonical            TEXT NOT NULL,
    policy_hash                 TEXT NOT NULL,
    context_digest              TEXT NOT NULL,
    assignment_mode             TEXT NOT NULL,
    fallback_reason             TEXT,
    rng_algorithm               TEXT,
    rng_seed                    TEXT,
    rng_draw                    NUMERIC(19,18),
    decision_time               TIMESTAMPTZ NOT NULL,
    expires_at                  TIMESTAMPTZ NOT NULL,
    operator_response           TEXT NOT NULL,
    eligible_candidate_count    INTEGER NOT NULL,
    returned_candidate_count    SMALLINT NOT NULL,
    truncated                   BOOLEAN NOT NULL,
    truncation_rule             JSONB NOT NULL,
    advisory_only               BOOLEAN NOT NULL DEFAULT true,
    changes_selector_score      BOOLEAN NOT NULL DEFAULT false,
    changes_admission           BOOLEAN NOT NULL DEFAULT false,
    created_at                  TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_flywheel_exploration_decision_fk
        FOREIGN KEY(company_id,selection_decision_id)
        REFERENCES company_flywheel_selection_decisions(company_id,id),
    CONSTRAINT company_flywheel_exploration_slate_fk
        FOREIGN KEY(company_id,slate_id)
        REFERENCES company_flywheel_selection_slates(company_id,id),
    CONSTRAINT company_flywheel_exploration_task_fk
        FOREIGN KEY(company_id,chosen_task_id) REFERENCES tasks(company_id,id),
    CONSTRAINT company_flywheel_exploration_rank_chk
        CHECK (chosen_rank BETWEEN 1 AND returned_candidate_count),
    CONSTRAINT company_flywheel_exploration_policy_version_chk
        CHECK (policy_version='hsm.flywheel.exploration-policy.v1'),
    CONSTRAINT company_flywheel_exploration_feature_version_chk
        CHECK (feature_schema_version='hsm.flywheel.exploration-features.v1'),
    CONSTRAINT company_flywheel_exploration_identity_version_chk
        CHECK (action_identity_version='hsm.flywheel.task-choice.uuid.v1'),
    CONSTRAINT company_flywheel_exploration_hashes_chk CHECK (
        jsonb_typeof(policy_snapshot)='object'
        AND (policy_snapshot->>'schema') IS NOT DISTINCT FROM policy_version
        AND (policy_snapshot->>'feature_schema_version')
            IS NOT DISTINCT FROM feature_schema_version
        AND (policy_snapshot->>'action_identity_version')
            IS NOT DISTINCT FROM action_identity_version
        AND (policy_snapshot->>'mode') IS NOT DISTINCT FROM assignment_mode
        AND policy_canonical::jsonb=policy_snapshot
        AND policy_hash ~ '^[0-9a-f]{64}$'
        AND policy_hash=encode(sha256(convert_to(policy_canonical,'UTF8')),'hex')
        AND context_digest ~ '^[0-9a-f]{64}$'
    ),
    CONSTRAINT company_flywheel_exploration_mode_chk CHECK (
        assignment_mode IN ('deterministic_shadow','randomized_shadow')
    ),
    CONSTRAINT company_flywheel_exploration_window_chk CHECK (expires_at > decision_time),
    CONSTRAINT company_flywheel_exploration_operator_chk CHECK (
        operator_response IN (
            'not_requested_shadow_only','pending','approved','rejected','expired','revoked'
        )
    ),
    CONSTRAINT company_flywheel_exploration_count_chk CHECK (
        returned_candidate_count BETWEEN 1 AND 50
        AND eligible_candidate_count >= returned_candidate_count
        AND truncated = (eligible_candidate_count > returned_candidate_count)
    ),
    CONSTRAINT company_flywheel_exploration_authority_chk CHECK (
        advisory_only AND NOT changes_selector_score AND NOT changes_admission
    ),
    UNIQUE(company_id,selection_decision_id),
    UNIQUE(company_id,slate_id)
);

CREATE UNIQUE INDEX uq_company_flywheel_exploration_decisions_company_id
    ON company_flywheel_exploration_decisions(company_id,id);
CREATE INDEX idx_company_flywheel_exploration_decisions_company_time
    ON company_flywheel_exploration_decisions(company_id,decision_time DESC,id DESC);

CREATE TABLE company_flywheel_exploration_propensities (
    id                          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id                  UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    exploration_decision_id     UUID NOT NULL,
    slate_id                    UUID NOT NULL,
    task_id                     UUID NOT NULL,
    rank                        SMALLINT NOT NULL,
    selected                    BOOLEAN NOT NULL,
    propensity                  NUMERIC(19,18) NOT NULL,
    feature_schema_version      TEXT NOT NULL,
    feature_digest              TEXT NOT NULL,
    feature_canonical           TEXT NOT NULL,
    feature_payload             JSONB NOT NULL,
    created_at                  TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_flywheel_exploration_propensity_decision_fk
        FOREIGN KEY(company_id,exploration_decision_id)
        REFERENCES company_flywheel_exploration_decisions(company_id,id)
        DEFERRABLE INITIALLY DEFERRED,
    CONSTRAINT company_flywheel_exploration_propensity_candidate_fk
        FOREIGN KEY(company_id,slate_id,task_id)
        REFERENCES company_flywheel_selection_slate_candidates(company_id,slate_id,task_id),
    CONSTRAINT company_flywheel_exploration_propensity_rank_chk CHECK (rank BETWEEN 1 AND 50),
    CONSTRAINT company_flywheel_exploration_propensity_value_chk
        CHECK (propensity >= 0 AND propensity <= 1),
    CONSTRAINT company_flywheel_exploration_propensity_feature_version_chk
        CHECK (feature_schema_version='hsm.flywheel.exploration-features.v1'),
    CONSTRAINT company_flywheel_exploration_propensity_digest_chk
        CHECK (
            feature_digest ~ '^[0-9a-f]{64}$'
            AND feature_canonical::jsonb=feature_payload
            AND feature_digest=encode(sha256(convert_to(feature_canonical,'UTF8')),'hex')
        ),
    CONSTRAINT company_flywheel_exploration_propensity_payload_chk
        CHECK (jsonb_typeof(feature_payload)='object'),
    UNIQUE(company_id,exploration_decision_id,rank),
    UNIQUE(company_id,exploration_decision_id,task_id)
);

CREATE INDEX idx_company_flywheel_exploration_propensities_company_task
    ON company_flywheel_exploration_propensities(company_id,task_id,created_at DESC);

CREATE OR REPLACE FUNCTION public.company_flywheel_exploration_propensities_reject_sealed_insert()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM pg_advisory_xact_lock(
        hashtext(NEW.company_id::text),
        hashtext(NEW.exploration_decision_id::text)
    );
    IF EXISTS (
        SELECT 1 FROM public.company_flywheel_exploration_decisions decision
         WHERE decision.company_id=NEW.company_id
           AND decision.id=NEW.exploration_decision_id
    ) THEN
        RAISE EXCEPTION 'company_flywheel_exploration_propensities decision is sealed';
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER company_flywheel_exploration_propensities_sealed_insert
BEFORE INSERT ON public.company_flywheel_exploration_propensities
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_exploration_propensities_reject_sealed_insert();

CREATE OR REPLACE FUNCTION public.company_flywheel_exploration_decisions_validate_and_seal()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    slate_row public.company_flywheel_selection_slates%ROWTYPE;
    decision_context_digest TEXT;
    actual_count INTEGER;
    actual_selected_count INTEGER;
    actual_selected_task UUID;
    actual_selected_rank SMALLINT;
    actual_selected_support NUMERIC;
    actual_min_rank SMALLINT;
    actual_max_rank SMALLINT;
    propensity_sum NUMERIC;
    nonselected_max NUMERIC;
    inconsistent_count INTEGER;
    candidate_identity TEXT;
    rng_binding TEXT;
    rng_hash BYTEA;
    rng_counter NUMERIC;
    expected_rng_draw NUMERIC;
    drawn_task_id UUID;
BEGIN
    PERFORM pg_advisory_xact_lock(
        hashtext(NEW.company_id::text),
        hashtext(NEW.id::text)
    );

    SELECT * INTO slate_row
      FROM public.company_flywheel_selection_slates slate
     WHERE slate.company_id=NEW.company_id AND slate.id=NEW.slate_id;
    IF NOT FOUND
       OR slate_row.decision_id<>NEW.selection_decision_id
       OR slate_row.selected_task_id<>NEW.chosen_task_id
       OR slate_row.selected_rank<>NEW.chosen_rank
       OR slate_row.evaluated_at<>NEW.decision_time
       OR slate_row.eligible_candidate_count<>NEW.eligible_candidate_count
       OR slate_row.returned_candidate_count<>NEW.returned_candidate_count
       OR slate_row.truncated<>NEW.truncated
       OR slate_row.truncation_rule<>NEW.truncation_rule THEN
        RAISE EXCEPTION 'exploration decision does not match sealed selection slate';
    END IF;

    SELECT decision.recommendation->>'advisory_context_digest'
      INTO decision_context_digest
      FROM public.company_flywheel_selection_decisions decision
     WHERE decision.company_id=NEW.company_id
       AND decision.id=NEW.selection_decision_id;
    IF NOT FOUND
       OR decision_context_digest IS NULL
       OR decision_context_digest !~ '^[0-9a-f]{64}$'
       OR NEW.context_digest IS DISTINCT FROM decision_context_digest THEN
        RAISE EXCEPTION 'exploration context does not match immutable selection decision';
    END IF;

    SELECT count(*)::integer,
           count(*) FILTER (WHERE selected)::integer,
           (array_agg(task_id ORDER BY rank) FILTER (WHERE selected))[1],
           min(rank) FILTER (WHERE selected),
           min(propensity) FILTER (WHERE selected),
           min(rank),max(rank),sum(propensity),
           COALESCE(max(propensity) FILTER (WHERE NOT selected),0),
           string_agg(task_id::text,',' ORDER BY rank)
      INTO actual_count,actual_selected_count,actual_selected_task,
           actual_selected_rank,actual_selected_support,actual_min_rank,
           actual_max_rank,propensity_sum,nonselected_max,candidate_identity
      FROM public.company_flywheel_exploration_propensities propensity
     WHERE propensity.company_id=NEW.company_id
       AND propensity.exploration_decision_id=NEW.id;

    SELECT count(*)::integer INTO inconsistent_count
      FROM public.company_flywheel_exploration_propensities propensity
      LEFT JOIN public.company_flywheel_selection_slate_candidates candidate
        ON candidate.company_id=propensity.company_id
       AND candidate.slate_id=propensity.slate_id
       AND candidate.task_id=propensity.task_id
     WHERE propensity.company_id=NEW.company_id
       AND propensity.exploration_decision_id=NEW.id
       AND (
           candidate.id IS NULL
           OR propensity.slate_id<>NEW.slate_id
           OR propensity.feature_schema_version<>NEW.feature_schema_version
           OR propensity.rank<>candidate.rank
           OR propensity.selected<>candidate.selected
           OR propensity.feature_payload IS DISTINCT FROM jsonb_build_object(
                'schema',propensity.feature_schema_version,
                'task_id',candidate.task_id,
                'rank',candidate.rank,
                'agent_ref',candidate.agent_ref,
                'score',candidate.score,
                'score_components',candidate.score_components,
                'score_components_digest',candidate.score_components_digest,
                'required_skills',candidate.required_skills,
                'matched_skills',candidate.matched_skills,
                'capability_fit',candidate.capability_fit,
                'evidence_status',candidate.evidence_status,
                'evidence_snapshot_digest',candidate.evidence_snapshot_digest,
                'omissions',jsonb_build_array(
                    'task_title','advisory_context_payload',
                    'bead_gate_payload','bead_capacity_payload'
                )
           )
       );

    IF actual_count<>NEW.returned_candidate_count
       OR actual_selected_count<>1
       OR actual_selected_task IS DISTINCT FROM NEW.chosen_task_id
       OR actual_selected_rank IS DISTINCT FROM NEW.chosen_rank
       OR actual_selected_support IS NULL OR actual_selected_support<=0
       OR actual_min_rank IS DISTINCT FROM 1
       OR actual_max_rank IS DISTINCT FROM NEW.returned_candidate_count
       OR abs(propensity_sum-1)>0.000000000001
       OR inconsistent_count<>0 THEN
        RAISE EXCEPTION 'invalid or incomplete exploration propensity evidence';
    END IF;

    IF NEW.assignment_mode='deterministic_shadow' AND (
        NEW.fallback_reason IS NULL OR btrim(NEW.fallback_reason)=''
        OR NEW.rng_algorithm IS NOT NULL OR NEW.rng_seed IS NOT NULL OR NEW.rng_draw IS NOT NULL
        OR actual_selected_support<>1 OR nonselected_max<>0
        OR NEW.operator_response<>'not_requested_shadow_only'
    ) THEN
        RAISE EXCEPTION 'invalid deterministic shadow fallback evidence';
    END IF;
    IF NEW.assignment_mode='randomized_shadow' AND (
        NEW.fallback_reason IS NOT NULL
        OR NEW.rng_algorithm IS NULL OR NEW.rng_algorithm<>'sha256-counter-v1'
        OR NEW.rng_seed IS NULL OR NEW.rng_seed !~ '^[0-9a-f]{64}$'
        OR NEW.rng_draw IS NULL OR NEW.rng_draw<0 OR NEW.rng_draw>=1
        OR NEW.operator_response<>'not_requested_shadow_only'
    ) THEN
        RAISE EXCEPTION 'invalid randomized shadow evidence';
    END IF;
    IF NEW.assignment_mode='randomized_shadow' THEN
        rng_binding := 'hsm.flywheel.sha256-counter-v1'
            || E'\ncompany_id=' || NEW.company_id::text
            || E'\nselected_task_id=' || NEW.chosen_task_id::text
            || E'\ncontext_digest=' || NEW.context_digest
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
        IF NEW.rng_draw IS DISTINCT FROM expected_rng_draw THEN
            RAISE EXCEPTION 'randomized shadow draw is not reproducible: expected %, got %',
                expected_rng_draw,NEW.rng_draw;
        END IF;

        SELECT bucket.task_id INTO drawn_task_id
          FROM (
              SELECT propensity.task_id,propensity.rank,
                     COALESCE(
                         sum(propensity.propensity) OVER (
                             ORDER BY propensity.rank
                             ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
                         ),0
                     ) AS lower_bound,
                     sum(propensity.propensity) OVER (
                         ORDER BY propensity.rank
                         ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW
                     ) AS upper_bound
                FROM public.company_flywheel_exploration_propensities propensity
               WHERE propensity.company_id=NEW.company_id
                 AND propensity.exploration_decision_id=NEW.id
          ) bucket
         WHERE NEW.rng_draw>=bucket.lower_bound
           AND NEW.rng_draw<bucket.upper_bound
         ORDER BY bucket.rank
         LIMIT 1;
        IF drawn_task_id IS DISTINCT FROM NEW.chosen_task_id THEN
            RAISE EXCEPTION 'randomized shadow draw does not select chosen task';
        END IF;
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER company_flywheel_exploration_decisions_validate
BEFORE INSERT ON public.company_flywheel_exploration_decisions
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_exploration_decisions_validate_and_seal();

CREATE OR REPLACE FUNCTION public.company_flywheel_exploration_decisions_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION 'company_flywheel_exploration_decisions is append-only';
END $$;

CREATE TRIGGER company_flywheel_exploration_decisions_append_only
BEFORE UPDATE OR DELETE ON public.company_flywheel_exploration_decisions
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_exploration_decisions_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_flywheel_exploration_propensities_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION 'company_flywheel_exploration_propensities is append-only';
END $$;

CREATE TRIGGER company_flywheel_exploration_propensities_append_only
BEFORE UPDATE OR DELETE ON public.company_flywheel_exploration_propensities
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_exploration_propensities_forbid_mutation();

ALTER TABLE company_flywheel_exploration_decisions ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_flywheel_exploration_decisions
    USING (company_id=app_current_company_id())
    WITH CHECK (company_id=app_current_company_id());
ALTER TABLE company_flywheel_exploration_propensities ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_flywheel_exploration_propensities
    USING (company_id=app_current_company_id())
    WITH CHECK (company_id=app_current_company_id());

REVOKE ALL ON company_flywheel_exploration_decisions,
    company_flywheel_exploration_propensities FROM PUBLIC;
GRANT SELECT,INSERT ON company_flywheel_exploration_decisions,
    company_flywheel_exploration_propensities TO hsm_company_runtime;
REVOKE UPDATE,DELETE ON company_flywheel_exploration_decisions,
    company_flywheel_exploration_propensities FROM hsm_company_runtime;
GRANT SELECT ON company_flywheel_exploration_decisions,
    company_flywheel_exploration_propensities TO hsm_company_readonly;

COMMENT ON TABLE company_flywheel_exploration_decisions IS
    'Immutable tenant-scoped shadow-only exploration policy/context/RNG/operator evidence; never execution authority.';
COMMENT ON TABLE company_flywheel_exploration_propensities IS
    'Exact selected and unselected action propensities bound to a sealed selector slate.';
