-- First-class Company OS decision episodes.
--
-- The root captures the sealed decision context. Events and evidence requests
-- are append-only; none of these tables grants action authority.

ALTER TABLE public.tasks
    ADD CONSTRAINT tasks_company_id_id_key UNIQUE (company_id, id);

ALTER TABLE public.goals
    ADD CONSTRAINT goals_company_id_id_key UNIQUE (company_id, id);

CREATE TABLE public.company_decision_episodes (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    id UUID NOT NULL,
    decision_key TEXT NOT NULL CHECK (
        decision_key = btrim(decision_key)
        AND char_length(decision_key) BETWEEN 1 AND 200
    ),
    task_id UUID,
    goal_id UUID,
    dri_ref TEXT NOT NULL CHECK (char_length(btrim(dri_ref)) > 0),
    document_schema TEXT NOT NULL DEFAULT 'hsm.company_os.decision_episode.v1'
        CHECK (document_schema = 'hsm.company_os.decision_episode.v1'),
    open_document JSONB NOT NULL CHECK (jsonb_typeof(open_document) = 'object'),
    open_digest TEXT NOT NULL CHECK (
        char_length(open_digest) = 71
        AND open_digest ~ '^sha256:[0-9a-f]{64}$'
    ),
    outcome_horizon_at TIMESTAMPTZ NOT NULL,
    opened_at TIMESTAMPTZ NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, id),
    UNIQUE (company_id, decision_key),
    CONSTRAINT company_decision_episode_task_tenant_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES public.tasks (company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_decision_episode_goal_tenant_fk
        FOREIGN KEY (company_id, goal_id)
        REFERENCES public.goals (company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_decision_episode_open_identity_check CHECK (
        open_document ->> 'episode_id' = id::text
        AND open_document ->> 'company_id' = company_id::text
        AND open_document ->> 'dri_ref' = dri_ref
        AND (open_document ->> 'opened_at')::timestamptz = opened_at
        AND (open_document ->> 'outcome_horizon_at')::timestamptz = outcome_horizon_at
        AND (
            (task_id IS NULL AND open_document ? 'task_id' AND open_document -> 'task_id' = 'null'::jsonb)
            OR open_document ->> 'task_id' = task_id::text
        )
        AND (
            (goal_id IS NULL AND open_document ? 'goal_id' AND open_document -> 'goal_id' = 'null'::jsonb)
            OR open_document ->> 'goal_id' = goal_id::text
        )
    )
);

CREATE INDEX company_decision_episodes_company_opened_idx
    ON public.company_decision_episodes(company_id, opened_at DESC, id);
CREATE INDEX company_decision_episodes_outcome_horizon_idx
    ON public.company_decision_episodes(company_id, outcome_horizon_at, id);

CREATE TABLE public.company_decision_episode_events (
    company_id UUID NOT NULL,
    episode_id UUID NOT NULL,
    sequence BIGINT NOT NULL CHECK (sequence > 0),
    event_kind TEXT NOT NULL CHECK (event_kind IN (
        'recommendation_recorded',
        'human_intervention_recorded',
        'decision_resolved',
        'outcome_observed',
        'learning_proposed'
    )),
    event_document JSONB NOT NULL CHECK (
        jsonb_typeof(event_document) = 'object'
        AND event_document ->> 'kind' = event_kind
    ),
    previous_event_hash TEXT,
    event_hash TEXT NOT NULL CHECK (
        char_length(event_hash) = 71
        AND event_hash ~ '^sha256:[0-9a-f]{64}$'
    ),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, episode_id, sequence),
    UNIQUE (company_id, episode_id, event_hash),
    CONSTRAINT company_decision_episode_event_root_fk
        FOREIGN KEY (company_id, episode_id)
        REFERENCES public.company_decision_episodes(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_decision_episode_event_chain_shape CHECK (
        (sequence = 1 AND previous_event_hash IS NULL)
        OR (
            sequence > 1
            AND previous_event_hash IS NOT NULL
            AND char_length(previous_event_hash) = 71
            AND previous_event_hash ~ '^sha256:[0-9a-f]{64}$'
        )
    )
);

CREATE TABLE public.company_decision_outcome_requests (
    company_id UUID NOT NULL,
    episode_id UUID NOT NULL,
    request_key TEXT NOT NULL CHECK (
        request_key = btrim(request_key)
        AND char_length(request_key) BETWEEN 1 AND 240
        AND request_key = 'decision-outcome:' || episode_id::text
    ),
    due_at TIMESTAMPTZ NOT NULL,
    requested_by TEXT NOT NULL CHECK (char_length(btrim(requested_by)) > 0),
    requested_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (requested_at >= due_at),
    PRIMARY KEY (company_id, episode_id),
    UNIQUE (company_id, request_key),
    CONSTRAINT company_decision_outcome_request_root_fk
        FOREIGN KEY (company_id, episode_id)
        REFERENCES public.company_decision_episodes(company_id, id)
        ON DELETE RESTRICT
);

CREATE INDEX company_decision_outcome_requests_due_idx
    ON public.company_decision_outcome_requests(company_id, due_at, episode_id);

CREATE OR REPLACE FUNCTION public.company_decision_ledger_reject_mutation()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% is append-only; attempted %', TG_TABLE_NAME, TG_OP
        USING ERRCODE = '55000';
END;
$$;

CREATE OR REPLACE FUNCTION public.company_decision_outcome_request_validate()
RETURNS trigger
LANGUAGE plpgsql
AS $$
DECLARE
    declared_horizon TIMESTAMPTZ;
BEGIN
    SELECT outcome_horizon_at
      INTO declared_horizon
      FROM public.company_decision_episodes
     WHERE company_id = NEW.company_id AND id = NEW.episode_id;
    IF declared_horizon IS NULL OR NEW.due_at <> declared_horizon THEN
        RAISE EXCEPTION 'outcome request does not match the declared decision horizon'
            USING ERRCODE = '23514';
    END IF;
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_decision_episode_events
         WHERE company_id = NEW.company_id
           AND episode_id = NEW.episode_id
           AND event_kind = 'decision_resolved'
    ) THEN
        RAISE EXCEPTION 'outcome request requires a resolved decision'
            USING ERRCODE = '23514';
    END IF;
    IF EXISTS (
        SELECT 1
          FROM public.company_decision_episode_events
         WHERE company_id = NEW.company_id
           AND episode_id = NEW.episode_id
           AND event_kind = 'outcome_observed'
           AND event_document #>> '{body,status}' IN ('mature', 'censored')
    ) THEN
        RAISE EXCEPTION 'outcome request cannot follow terminal outcome evidence'
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_decision_episodes_append_only
    BEFORE UPDATE OR DELETE ON public.company_decision_episodes
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_ledger_reject_mutation();

CREATE TRIGGER company_decision_episode_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_decision_episode_events
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_ledger_reject_mutation();

CREATE TRIGGER company_decision_outcome_requests_append_only
    BEFORE UPDATE OR DELETE ON public.company_decision_outcome_requests
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_ledger_reject_mutation();

CREATE TRIGGER company_decision_outcome_requests_validate
    BEFORE INSERT ON public.company_decision_outcome_requests
    FOR EACH ROW EXECUTE FUNCTION public.company_decision_outcome_request_validate();

ALTER TABLE public.company_decision_episodes ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_decision_episodes FORCE ROW LEVEL SECURITY;
CREATE POLICY company_decision_episodes_tenant_isolation
ON public.company_decision_episodes
USING (company_id = app_current_company_id())
WITH CHECK (company_id = app_current_company_id());

ALTER TABLE public.company_decision_episode_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_decision_episode_events FORCE ROW LEVEL SECURITY;
CREATE POLICY company_decision_episode_events_tenant_isolation
ON public.company_decision_episode_events
USING (company_id = app_current_company_id())
WITH CHECK (company_id = app_current_company_id());

ALTER TABLE public.company_decision_outcome_requests ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_decision_outcome_requests FORCE ROW LEVEL SECURITY;
CREATE POLICY company_decision_outcome_requests_tenant_isolation
ON public.company_decision_outcome_requests
USING (company_id = app_current_company_id())
WITH CHECK (company_id = app_current_company_id());

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON
            public.company_decision_episodes,
            public.company_decision_episode_events,
            public.company_decision_outcome_requests
        TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON
            public.company_decision_episodes,
            public.company_decision_episode_events,
            public.company_decision_outcome_requests
        TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON
            public.company_decision_episodes,
            public.company_decision_episode_events,
            public.company_decision_outcome_requests
        TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON
            public.company_decision_episodes,
            public.company_decision_episode_events,
            public.company_decision_outcome_requests
        TO hsm_admin;
    END IF;
END
$$;

COMMENT ON TABLE public.company_decision_episodes IS
    'Immutable sealed context for one decision episode. This record is evidence, never execution authority.';
COMMENT ON TABLE public.company_decision_episode_events IS
    'Append-only hash-chained decision facts replayed by company-os-core.';
COMMENT ON TABLE public.company_decision_outcome_requests IS
    'Immutable request for accountable evidence after a decision outcome horizon; status is derived from appended outcome events.';
