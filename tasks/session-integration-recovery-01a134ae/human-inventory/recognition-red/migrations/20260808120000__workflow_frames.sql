-- Durable node-attempt index for workflow definitions (hsm-80yk.3).
--
-- run_execution_events remains the append-only event source. A frame is the
-- tenant-scoped index/checkpoint for one node attempt under one immutable
-- definition version and one already-admitted canonical Company OS run.

CREATE TABLE company_workflow_frames (
    id                              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id                      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    workflow_run_id                 UUID NOT NULL,
    workflow_task_id                UUID NOT NULL,
    workflow_definition_id          UUID NOT NULL,
    workflow_definition_version_id  UUID NOT NULL,
    definition_version              INTEGER NOT NULL CHECK (definition_version > 0),
    definition_hash                 TEXT NOT NULL
        CHECK (definition_hash ~ '^sha256:[0-9a-f]{64}$'),
    node_id                         TEXT NOT NULL
        CHECK (length(btrim(node_id)) BETWEEN 1 AND 128),
    node_kind                       TEXT NOT NULL
        CHECK (node_kind IN ('sequence','task','approval','review','wait','parallel','loop')),
    node_order                      INTEGER NOT NULL CHECK (node_order >= 0),
    attempt                         INTEGER NOT NULL CHECK (attempt > 0),
    parent_frame_id                 UUID,
    iteration_index                 INTEGER CHECK (iteration_index > 0),
    composition_child_index         INTEGER CHECK (composition_child_index >= 0),
    isolation_key                   TEXT CHECK (
        isolation_key IS NULL OR length(btrim(isolation_key)) BETWEEN 1 AND 256
    ),
    status                          TEXT NOT NULL DEFAULT 'queued'
        CHECK (status IN (
            'queued','running','waiting','settlement_pending','succeeded',
            'failed','cancelled','skipped','interrupted'
        )),
    start_event_seq                 BIGINT CHECK (start_event_seq > 0),
    end_event_seq                   BIGINT CHECK (end_event_seq > 0),
    input_digest                    TEXT CHECK (input_digest ~ '^sha256:[0-9a-f]{64}$'),
    output_digest                   TEXT CHECK (output_digest ~ '^sha256:[0-9a-f]{64}$'),
    output_refs                     JSONB NOT NULL DEFAULT '[]'::jsonb
        CHECK (jsonb_typeof(output_refs) = 'array'),
    node_task_id                    UUID,
    node_run_id                     UUID,
    wait_condition_id               UUID,
    approval_request_id             UUID,
    producer_actor                  TEXT,
    reviewer_actor                  TEXT,
    executor_evidence               JSONB NOT NULL DEFAULT '{}'::jsonb
        CHECK (jsonb_typeof(executor_evidence) = 'object'),
    created_at                      TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    started_at                      TIMESTAMPTZ,
    finished_at                     TIMESTAMPTZ,

    CONSTRAINT company_workflow_frames_workflow_run_fk
        FOREIGN KEY (company_id, workflow_run_id)
        REFERENCES agent_runs_stored(company_id, id),
    CONSTRAINT company_workflow_frames_workflow_task_fk
        FOREIGN KEY (company_id, workflow_task_id)
        REFERENCES tasks(company_id, id),
    CONSTRAINT company_workflow_frames_definition_fk
        FOREIGN KEY (company_id, workflow_definition_id)
        REFERENCES company_workflow_definitions(company_id, id),
    CONSTRAINT company_workflow_frames_definition_version_company_fk
        FOREIGN KEY (company_id, workflow_definition_version_id)
        REFERENCES company_workflow_definition_versions(company_id, id),
    CONSTRAINT company_workflow_frames_definition_version_identity_fk
        FOREIGN KEY (workflow_definition_id, workflow_definition_version_id)
        REFERENCES company_workflow_definition_versions(definition_id, id),
    CONSTRAINT company_workflow_frames_node_task_fk
        FOREIGN KEY (company_id, node_task_id)
        REFERENCES tasks(company_id, id),
    CONSTRAINT company_workflow_frames_node_run_fk
        FOREIGN KEY (company_id, node_run_id)
        REFERENCES agent_runs_stored(company_id, id),
    CONSTRAINT company_workflow_frames_event_bounds_check
        CHECK (
            end_event_seq IS NULL
            OR (start_event_seq IS NOT NULL AND end_event_seq >= start_event_seq)
        ),
    CONSTRAINT company_workflow_frames_actor_pair_check
        CHECK (
            (producer_actor IS NULL OR length(btrim(producer_actor)) > 0)
            AND (reviewer_actor IS NULL OR length(btrim(reviewer_actor)) > 0)
        ),
    CONSTRAINT company_workflow_frames_review_independence_check
        CHECK (
            node_kind <> 'review'
            OR reviewer_actor IS NULL
            OR producer_actor IS NULL
            OR lower(btrim(reviewer_actor)) <> lower(btrim(producer_actor))
        ),
    UNIQUE (company_id, id),
    UNIQUE (workflow_run_id, id),
    UNIQUE (
        company_id, workflow_run_id, workflow_definition_version_id,
        node_id, attempt, id
    ),
    -- The run-event identity FK below references the five stable frame
    -- coordinates; the key must exist without the surrogate id as well.
    UNIQUE (
        company_id, workflow_run_id, workflow_definition_version_id,
        node_id, attempt
    )
);

ALTER TABLE company_workflow_frames
    ADD CONSTRAINT company_workflow_frames_parent_fk
    FOREIGN KEY (workflow_run_id, parent_frame_id)
    REFERENCES company_workflow_frames(workflow_run_id, id);

CREATE INDEX company_workflow_frames_run_order_idx
    ON company_workflow_frames(workflow_run_id, node_order, attempt DESC);
CREATE UNIQUE INDEX company_workflow_frames_root_identity_idx
    ON company_workflow_frames(workflow_run_id,node_id,attempt)
    WHERE parent_frame_id IS NULL;
CREATE UNIQUE INDEX company_workflow_frames_child_identity_idx
    ON company_workflow_frames(
        workflow_run_id,parent_frame_id,node_id,COALESCE(iteration_index,0),attempt
    ) WHERE parent_frame_id IS NOT NULL;
CREATE INDEX company_workflow_frames_active_idx
    ON company_workflow_frames(company_id, status, created_at)
    WHERE status IN ('queued','running','waiting','settlement_pending');
CREATE INDEX company_workflow_frames_node_task_idx
    ON company_workflow_frames(node_task_id) WHERE node_task_id IS NOT NULL;
CREATE INDEX company_workflow_frames_node_run_idx
    ON company_workflow_frames(node_run_id) WHERE node_run_id IS NOT NULL;

ALTER TABLE run_execution_events
    ADD COLUMN workflow_frame_id UUID,
    ADD COLUMN workflow_definition_version_id UUID,
    ADD COLUMN workflow_node_id TEXT,
    ADD COLUMN workflow_attempt INTEGER;

ALTER TABLE run_execution_events
    ADD CONSTRAINT run_execution_events_workflow_identity_shape_check
    CHECK (
        (workflow_frame_id IS NULL
         AND workflow_definition_version_id IS NULL
         AND workflow_node_id IS NULL
         AND workflow_attempt IS NULL)
        OR
        (workflow_frame_id IS NOT NULL
         AND workflow_definition_version_id IS NOT NULL
         AND length(btrim(workflow_node_id)) BETWEEN 1 AND 128
         AND workflow_attempt > 0)
    ),
    ADD CONSTRAINT run_execution_events_workflow_frame_identity_fk
    FOREIGN KEY (
        company_id, run_id, workflow_definition_version_id,
        workflow_node_id, workflow_attempt, workflow_frame_id
    ) REFERENCES company_workflow_frames(
        company_id, workflow_run_id, workflow_definition_version_id,
        node_id, attempt, id
    );

CREATE INDEX run_execution_events_workflow_frame_idx
    ON run_execution_events(workflow_frame_id, event_seq);

CREATE OR REPLACE FUNCTION company_workflow_frame_admit(
    p_company_id UUID,
    p_workflow_run_id UUID,
    p_workflow_definition_version_id UUID,
    p_node_id TEXT,
    p_node_kind TEXT,
    p_node_order INTEGER,
    p_parent_frame_id UUID DEFAULT NULL,
    p_input_digest TEXT DEFAULT NULL,
    p_producer_actor TEXT DEFAULT NULL,
    p_reviewer_actor TEXT DEFAULT NULL,
    p_iteration_index INTEGER DEFAULT NULL,
    p_composition_child_index INTEGER DEFAULT NULL,
    p_isolation_key TEXT DEFAULT NULL
) RETURNS JSONB
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    root_task_id UUID;
    root_run_status TEXT;
    v_definition_id UUID;
    v_definition_version INTEGER;
    v_definition_hash TEXT;
    latest company_workflow_frames%ROWTYPE;
    admitted company_workflow_frames%ROWTYPE;
    next_attempt INTEGER;
    next_event_seq BIGINT;
    parent_node_kind TEXT;
BEGIN
    IF p_company_id IS DISTINCT FROM app_current_company_id() THEN
        RAISE EXCEPTION 'workflow frame tenant context mismatch'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_node_kind NOT IN ('sequence','task','approval','review','wait','parallel','loop') THEN
        RAISE EXCEPTION 'node kind % is not supported by the workflow frame runtime', p_node_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_node_order < 0 OR length(btrim(p_node_id)) NOT BETWEEN 1 AND 128 THEN
        RAISE EXCEPTION 'workflow node identity is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_input_digest IS NOT NULL
       AND p_input_digest !~ '^sha256:[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'workflow frame input digest is invalid'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT task_id
      INTO root_task_id
      FROM agent_runs
     WHERE company_id = p_company_id AND id = p_workflow_run_id;
    IF NOT FOUND OR root_task_id IS NULL THEN
        RAISE EXCEPTION 'workflow frame requires an existing task-bound run'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    PERFORM id FROM tasks
     WHERE company_id = p_company_id AND id = root_task_id
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'workflow run task is missing'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    SELECT task_id, status
      INTO root_task_id, root_run_status
      FROM agent_runs
     WHERE company_id = p_company_id AND id = p_workflow_run_id
     FOR UPDATE;
    IF NOT FOUND OR root_task_id IS NULL THEN
        RAISE EXCEPTION 'workflow frame run changed during admission'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    SELECT definition_id, version, definition_hash
      INTO v_definition_id, v_definition_version, v_definition_hash
      FROM company_workflow_definition_versions
     WHERE company_id = p_company_id AND id = p_workflow_definition_version_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'workflow definition version is missing in this company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    IF NOT EXISTS (
        SELECT 1
          FROM tasks task,
               LATERAL jsonb_array_elements(task.capability_refs) capability
         WHERE task.company_id = p_company_id
           AND task.id = root_task_id
           AND capability->>'kind' = 'workflow_definition'
           AND capability->>'workflow_definition_version_id' = p_workflow_definition_version_id::text
           AND capability->>'content_hash' = v_definition_hash
    ) THEN
        RAISE EXCEPTION 'workflow run task does not carry the exact immutable definition ref'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_parent_frame_id IS NOT NULL THEN
        SELECT node_kind INTO parent_node_kind FROM company_workflow_frames
         WHERE company_id = p_company_id
           AND workflow_run_id = p_workflow_run_id
           AND id = p_parent_frame_id;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'workflow parent frame does not belong to this run'
                USING ERRCODE = 'foreign_key_violation';
        END IF;
        IF parent_node_kind NOT IN ('parallel','loop')
           OR p_composition_child_index IS NULL
           OR (parent_node_kind='loop' AND p_iteration_index IS NULL)
           OR (parent_node_kind='parallel' AND p_iteration_index IS NOT NULL) THEN
            RAISE EXCEPTION 'workflow composition child identity is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSIF p_iteration_index IS NOT NULL
       OR p_composition_child_index IS NOT NULL OR p_isolation_key IS NOT NULL THEN
        RAISE EXCEPTION 'root workflow frame cannot carry composition child identity'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT * INTO latest
      FROM company_workflow_frames
     WHERE company_id = p_company_id
       AND workflow_run_id = p_workflow_run_id
       AND node_id = p_node_id
       AND parent_frame_id IS NOT DISTINCT FROM p_parent_frame_id
       AND iteration_index IS NOT DISTINCT FROM p_iteration_index
     ORDER BY attempt DESC
     LIMIT 1;
    IF FOUND AND latest.status IN (
        'queued','running','waiting','settlement_pending','succeeded','skipped','cancelled'
    ) THEN
        RETURN jsonb_build_object('created', false, 'frame', to_jsonb(latest));
    END IF;
    IF root_run_status NOT IN ('running','waiting','deferred') THEN
        RAISE EXCEPTION 'workflow run is not active (status=%)', root_run_status
            USING ERRCODE = 'check_violation';
    END IF;
    next_attempt := COALESCE(latest.attempt, 0) + 1;

    INSERT INTO company_workflow_frames(
        company_id, workflow_run_id, workflow_task_id,
        workflow_definition_id, workflow_definition_version_id,
        definition_version, definition_hash, node_id, node_kind, node_order,
        attempt, parent_frame_id, iteration_index, composition_child_index,
        isolation_key, input_digest, producer_actor, reviewer_actor
    ) VALUES (
        p_company_id, p_workflow_run_id, root_task_id,
        v_definition_id, p_workflow_definition_version_id,
        v_definition_version, v_definition_hash, p_node_id, p_node_kind, p_node_order,
        next_attempt, p_parent_frame_id, p_iteration_index,
        p_composition_child_index, p_isolation_key, p_input_digest,
        p_producer_actor, p_reviewer_actor
    ) RETURNING * INTO admitted;

    UPDATE agent_runs AS run
       SET next_event_seq = run.next_event_seq + 1
     WHERE run.company_id = p_company_id AND run.id = p_workflow_run_id
     RETURNING run.next_event_seq INTO next_event_seq;
    INSERT INTO run_execution_events(
        run_id, company_id, task_id, event_seq, event_type, phase, payload,
        workflow_frame_id, workflow_definition_version_id,
        workflow_node_id, workflow_attempt
    ) VALUES (
        p_workflow_run_id, p_company_id, root_task_id, next_event_seq,
        'workflow_frame_queued', 'workflow',
        jsonb_build_object(
            'frame_id', admitted.id, 'node_id', admitted.node_id,
            'node_kind', admitted.node_kind, 'attempt', admitted.attempt,
            'definition_hash', admitted.definition_hash,
            'parent_frame_id', admitted.parent_frame_id,
            'iteration_index', admitted.iteration_index,
            'composition_child_index', admitted.composition_child_index,
            'isolation_key', admitted.isolation_key
        ),
        admitted.id, admitted.workflow_definition_version_id,
        admitted.node_id, admitted.attempt
    );
    RETURN jsonb_build_object('created', true, 'frame', to_jsonb(admitted));
END
$$;

CREATE OR REPLACE FUNCTION company_workflow_frame_transition(
    p_company_id UUID,
    p_frame_id UUID,
    p_expected_status TEXT,
    p_new_status TEXT,
    p_payload JSONB DEFAULT '{}'::jsonb,
    p_output_digest TEXT DEFAULT NULL,
    p_output_refs JSONB DEFAULT NULL,
    p_node_task_id UUID DEFAULT NULL,
    p_node_run_id UUID DEFAULT NULL,
    p_wait_condition_id UUID DEFAULT NULL,
    p_approval_request_id UUID DEFAULT NULL,
    p_executor_evidence JSONB DEFAULT NULL
) RETURNS JSONB
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    frame company_workflow_frames%ROWTYPE;
    transitioned company_workflow_frames%ROWTYPE;
    run_status TEXT;
    next_event_seq BIGINT;
    terminal BOOLEAN;
    node_run_status TEXT;
    node_task_state TEXT;
    node_run_actor TEXT;
    approval_status TEXT;
BEGIN
    IF p_company_id IS DISTINCT FROM app_current_company_id() THEN
        RAISE EXCEPTION 'workflow frame tenant context mismatch'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_payload IS NULL OR jsonb_typeof(p_payload) <> 'object'
       OR (p_output_refs IS NOT NULL AND jsonb_typeof(p_output_refs) <> 'array')
       OR (p_executor_evidence IS NOT NULL AND jsonb_typeof(p_executor_evidence) <> 'object') THEN
        RAISE EXCEPTION 'workflow frame transition evidence has an invalid shape'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_output_digest IS NOT NULL
       AND p_output_digest !~ '^sha256:[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'workflow frame output digest is invalid'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT * INTO frame FROM company_workflow_frames
     WHERE company_id = p_company_id AND id = p_frame_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'workflow frame not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    PERFORM id FROM tasks
     WHERE company_id = p_company_id AND id = frame.workflow_task_id
     FOR UPDATE;
    SELECT status INTO run_status FROM agent_runs
     WHERE company_id = p_company_id AND id = frame.workflow_run_id
     FOR UPDATE;
    SELECT * INTO frame FROM company_workflow_frames
     WHERE company_id = p_company_id AND id = p_frame_id
     FOR UPDATE;

    IF frame.status <> p_expected_status THEN
        RAISE EXCEPTION 'workflow frame status changed (expected %, actual %)',
            p_expected_status, frame.status
            USING ERRCODE = 'serialization_failure';
    END IF;
    IF run_status = 'settlement_pending' THEN
        RAISE EXCEPTION 'workflow frames are immutable while run settlement is pending'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT (
        (frame.status = 'queued' AND p_new_status IN ('running','waiting','skipped','cancelled'))
        OR (frame.status = 'running' AND p_new_status IN (
            'waiting','settlement_pending','succeeded','failed','cancelled','interrupted'
        ))
        OR (frame.status = 'waiting' AND p_new_status IN (
            'running','failed','cancelled','interrupted'
        ))
        OR (frame.status = 'settlement_pending' AND p_new_status IN ('succeeded','failed'))
    ) THEN
        RAISE EXCEPTION 'invalid workflow frame transition from % to %', frame.status, p_new_status
            USING ERRCODE = 'check_violation';
    END IF;
    IF frame.node_kind = 'review'
       AND p_new_status IN ('running','succeeded')
       AND (
           frame.producer_actor IS NULL OR frame.reviewer_actor IS NULL
           OR lower(btrim(frame.producer_actor)) = lower(btrim(frame.reviewer_actor))
       ) THEN
        RAISE EXCEPTION 'independent review requires distinct producer and reviewer identities'
            USING ERRCODE = 'check_violation';
    END IF;

    IF p_new_status = 'succeeded'
       AND frame.node_kind IN ('task','review')
       AND (
           COALESCE(p_node_task_id, frame.node_task_id) IS NULL
           OR COALESCE(p_node_run_id, frame.node_run_id) IS NULL
       ) THEN
        RAISE EXCEPTION 'workflow task frame requires canonical node task/run settlement evidence'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_new_status = 'succeeded' AND COALESCE(p_node_run_id, frame.node_run_id) IS NOT NULL THEN
        SELECT run.status, task.state,
               COALESCE(agent.name, task.checked_out_by, task.owner_persona)
          INTO node_run_status, node_task_state, node_run_actor
          FROM agent_runs run
          JOIN tasks task ON task.company_id=run.company_id AND task.id=run.task_id
          LEFT JOIN company_agents agent
            ON agent.company_id=run.company_id AND agent.id=run.company_agent_id
         WHERE run.company_id=p_company_id
           AND run.id=COALESCE(p_node_run_id, frame.node_run_id)
           AND task.id=COALESCE(p_node_task_id, frame.node_task_id);
        IF NOT FOUND OR node_run_status <> 'success' OR node_task_state NOT IN ('done','closed') THEN
            RAISE EXCEPTION 'workflow task frame cannot succeed before canonical run/task settlement'
                USING ERRCODE = 'check_violation';
        END IF;
        IF frame.node_kind IN ('task','review') AND node_run_actor IS NULL THEN
            RAISE EXCEPTION 'workflow task settlement lacks canonical executor identity'
                USING ERRCODE = 'check_violation';
        END IF;
        IF frame.node_kind = 'review'
           AND lower(btrim(node_run_actor)) <> lower(btrim(frame.reviewer_actor)) THEN
            RAISE EXCEPTION 'workflow reviewer does not match the canonical child-run executor'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    IF p_new_status = 'succeeded' AND frame.node_kind = 'approval' THEN
        SELECT status INTO approval_status
          FROM company_approval_requests
         WHERE company_id=p_company_id
           AND id=COALESCE(p_approval_request_id, frame.approval_request_id)
           AND decided_at IS NOT NULL;
        IF approval_status IS DISTINCT FROM 'approved' THEN
            RAISE EXCEPTION 'workflow approval frame requires an approved canonical request'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    IF p_new_status = 'succeeded' AND frame.node_kind = 'wait' THEN
        IF run_status <> 'running'
           OR COALESCE(p_wait_condition_id, frame.wait_condition_id) IS NULL
           OR EXISTS (
               SELECT 1 FROM run_wait_conditions
                WHERE company_id=p_company_id
                  AND id=COALESCE(p_wait_condition_id, frame.wait_condition_id)
           ) THEN
            RAISE EXCEPTION 'workflow wait frame requires a satisfied canonical wait condition'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;

    terminal := p_new_status IN ('succeeded','failed','cancelled','skipped','interrupted');
    UPDATE agent_runs AS run
       SET next_event_seq = run.next_event_seq + 1
     WHERE run.company_id = p_company_id AND run.id = frame.workflow_run_id
     RETURNING run.next_event_seq INTO next_event_seq;
    UPDATE company_workflow_frames
       SET status = p_new_status,
           start_event_seq = COALESCE(start_event_seq, next_event_seq),
           end_event_seq = CASE WHEN terminal THEN next_event_seq ELSE NULL END,
           started_at = CASE
               WHEN p_new_status IN ('running','waiting')
               THEN COALESCE(started_at, clock_timestamp())
               ELSE started_at
           END,
           finished_at = CASE WHEN terminal THEN clock_timestamp() ELSE NULL END,
           output_digest = COALESCE(p_output_digest, output_digest),
           output_refs = COALESCE(p_output_refs, output_refs),
           node_task_id = COALESCE(p_node_task_id, node_task_id),
           node_run_id = COALESCE(p_node_run_id, node_run_id),
           wait_condition_id = COALESCE(p_wait_condition_id, wait_condition_id),
           approval_request_id = COALESCE(p_approval_request_id, approval_request_id),
           producer_actor = CASE
               WHEN node_kind='task' AND p_new_status='succeeded'
               THEN node_run_actor
               ELSE producer_actor
           END,
           reviewer_actor = CASE
               WHEN node_kind='review' AND p_new_status='succeeded'
               THEN node_run_actor
               ELSE reviewer_actor
           END,
           executor_evidence = COALESCE(p_executor_evidence, executor_evidence)
     WHERE company_id = p_company_id AND id = p_frame_id
     RETURNING * INTO transitioned;

    INSERT INTO run_execution_events(
        run_id, company_id, task_id, event_seq, event_type, phase, payload,
        workflow_frame_id, workflow_definition_version_id,
        workflow_node_id, workflow_attempt
    ) VALUES (
        transitioned.workflow_run_id, transitioned.company_id,
        transitioned.workflow_task_id, next_event_seq,
        'workflow_frame_' || p_new_status, 'workflow',
        p_payload || jsonb_build_object(
            'frame_id', transitioned.id, 'node_id', transitioned.node_id,
            'node_kind', transitioned.node_kind, 'attempt', transitioned.attempt,
            'definition_hash', transitioned.definition_hash,
            'status', transitioned.status
        ),
        transitioned.id, transitioned.workflow_definition_version_id,
        transitioned.node_id, transitioned.attempt
    );
    RETURN to_jsonb(transitioned);
END
$$;

CREATE OR REPLACE FUNCTION company_workflow_frames_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION 'workflow frames are function-owned and not directly mutable'
        USING ERRCODE = 'insufficient_privilege';
END
$$;

CREATE TRIGGER company_workflow_frames_forbid_delete_trg
    BEFORE DELETE ON company_workflow_frames
    FOR EACH ROW EXECUTE FUNCTION company_workflow_frames_forbid_mutation();

ALTER TABLE company_workflow_frames ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_workflow_frames
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

REVOKE ALL ON company_workflow_frames FROM PUBLIC;
REVOKE ALL ON FUNCTION company_workflow_frame_admit(
    UUID,UUID,UUID,TEXT,TEXT,INTEGER,UUID,TEXT,TEXT,TEXT,INTEGER,INTEGER,TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_workflow_frame_transition(
    UUID,UUID,TEXT,TEXT,JSONB,TEXT,JSONB,UUID,UUID,UUID,UUID,JSONB
) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT ON company_workflow_frames TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION company_workflow_frame_admit(
            UUID,UUID,UUID,TEXT,TEXT,INTEGER,UUID,TEXT,TEXT,TEXT,INTEGER,INTEGER,TEXT
        ) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION company_workflow_frame_transition(
            UUID,UUID,TEXT,TEXT,JSONB,TEXT,JSONB,UUID,UUID,UUID,UUID,JSONB
        ) TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON company_workflow_frames TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE company_workflow_frames IS
    'Durable node-attempt index/checkpoint over canonical tasks, agent_runs, and run_execution_events; not a scheduler or second event ledger.';
