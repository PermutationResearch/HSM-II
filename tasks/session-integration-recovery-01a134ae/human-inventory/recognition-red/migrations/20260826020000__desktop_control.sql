-- Optional high-risk desktop control plane. Observation identities and action
-- claims are immutable/fenced; this schema grants no ambient host authority.

CREATE TABLE public.company_desktop_adapters (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    adapter_id UUID NOT NULL,
    generation BIGINT NOT NULL,
    platform TEXT NOT NULL,
    status TEXT NOT NULL,
    capabilities JSONB NOT NULL DEFAULT '[]'::jsonb,
    protocol_version TEXT NOT NULL,
    last_heartbeat_at TIMESTAMPTZ NOT NULL,
    is_current BOOLEAN NOT NULL DEFAULT TRUE,
    last_error TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    PRIMARY KEY(company_id,adapter_id,generation),
    CONSTRAINT company_desktop_adapters_generation_chk CHECK (generation > 0),
    CONSTRAINT company_desktop_adapters_status_chk
        CHECK (status IN ('healthy','degraded','permission_denied','offline')),
    CONSTRAINT company_desktop_adapters_shape_chk
        CHECK (jsonb_typeof(capabilities)='array'),
    CONSTRAINT company_desktop_adapters_text_chk CHECK (
        platform=btrim(platform) AND platform<>'' AND char_length(platform)<=100
        AND protocol_version=btrim(protocol_version) AND protocol_version<>''
        AND char_length(protocol_version)<=100
        AND (last_error IS NULL OR char_length(last_error)<=1000)
    )
);

CREATE UNIQUE INDEX company_desktop_adapters_current_idx
    ON public.company_desktop_adapters(company_id,adapter_id)
    WHERE is_current;

CREATE TABLE public.company_desktop_frames (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    frame_id UUID NOT NULL,
    run_id UUID NOT NULL,
    adapter_id UUID NOT NULL,
    adapter_generation BIGINT NOT NULL,
    sequence BIGINT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    scale_factor DOUBLE PRECISION NOT NULL,
    display_origin_x INTEGER NOT NULL DEFAULT 0,
    display_origin_y INTEGER NOT NULL DEFAULT 0,
    screenshot_digest TEXT NOT NULL,
    artifact_ref TEXT,
    captured_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    is_current BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    PRIMARY KEY(company_id,frame_id),
    UNIQUE(company_id,adapter_id,adapter_generation,sequence),
    CONSTRAINT company_desktop_frames_run_fk
        FOREIGN KEY(company_id,run_id) REFERENCES public.agent_runs_stored(company_id,id) ON DELETE CASCADE,
    CONSTRAINT company_desktop_frames_adapter_fk
        FOREIGN KEY(company_id,adapter_id,adapter_generation)
        REFERENCES public.company_desktop_adapters(company_id,adapter_id,generation) ON DELETE RESTRICT,
    CONSTRAINT company_desktop_frames_geometry_chk CHECK (
        sequence>0 AND width>0 AND width<=32768 AND height>0 AND height<=32768
        AND scale_factor>0 AND scale_factor<=16
    ),
    CONSTRAINT company_desktop_frames_digest_chk
        CHECK (screenshot_digest ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT company_desktop_frames_expiry_chk CHECK (expires_at>captured_at),
    CONSTRAINT company_desktop_frames_artifact_chk
        CHECK (artifact_ref IS NULL OR (btrim(artifact_ref)<>'' AND char_length(artifact_ref)<=1000))
);

CREATE UNIQUE INDEX company_desktop_frames_current_idx
    ON public.company_desktop_frames(company_id,adapter_id,adapter_generation)
    WHERE is_current;

CREATE TABLE public.company_desktop_ui_snapshots (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    snapshot_id UUID NOT NULL,
    frame_id UUID NOT NULL,
    run_id UUID NOT NULL,
    adapter_id UUID NOT NULL,
    adapter_generation BIGINT NOT NULL,
    tree_digest TEXT NOT NULL,
    node_count INTEGER NOT NULL,
    artifact_ref TEXT,
    captured_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    is_current BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    PRIMARY KEY(company_id,snapshot_id),
    CONSTRAINT company_desktop_snapshots_frame_fk
        FOREIGN KEY(company_id,frame_id) REFERENCES public.company_desktop_frames(company_id,frame_id) ON DELETE CASCADE,
    CONSTRAINT company_desktop_snapshots_run_fk
        FOREIGN KEY(company_id,run_id) REFERENCES public.agent_runs_stored(company_id,id) ON DELETE CASCADE,
    CONSTRAINT company_desktop_snapshots_adapter_fk
        FOREIGN KEY(company_id,adapter_id,adapter_generation)
        REFERENCES public.company_desktop_adapters(company_id,adapter_id,generation) ON DELETE RESTRICT,
    CONSTRAINT company_desktop_snapshots_digest_chk
        CHECK (tree_digest ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT company_desktop_snapshots_count_chk CHECK (node_count>=0 AND node_count<=1000000),
    CONSTRAINT company_desktop_snapshots_expiry_chk CHECK (expires_at>captured_at),
    CONSTRAINT company_desktop_snapshots_artifact_chk
        CHECK (artifact_ref IS NULL OR (btrim(artifact_ref)<>'' AND char_length(artifact_ref)<=1000))
);

CREATE UNIQUE INDEX company_desktop_snapshots_current_idx
    ON public.company_desktop_ui_snapshots(company_id,adapter_id,adapter_generation)
    WHERE is_current;

-- Observation evidence is immutable after insertion. The only legal update is
-- the monotonic current -> superseded transition used when a fresher frame or
-- snapshot arrives. This makes frame/snapshot fencing a database invariant,
-- rather than an API convention that another runtime writer could bypass.
CREATE OR REPLACE FUNCTION public.company_desktop_observation_immutable_guard()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION '% is immutable',TG_TABLE_NAME USING ERRCODE='55000';
    END IF;
    IF (to_jsonb(NEW) - 'is_current') IS DISTINCT FROM (to_jsonb(OLD) - 'is_current')
       OR NOT OLD.is_current
       OR NEW.is_current THEN
        RAISE EXCEPTION '% observation evidence is immutable',TG_TABLE_NAME
            USING ERRCODE='55000';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_desktop_frames_immutable
    BEFORE UPDATE OR DELETE ON public.company_desktop_frames
    FOR EACH ROW EXECUTE FUNCTION public.company_desktop_observation_immutable_guard();
CREATE TRIGGER company_desktop_snapshots_immutable
    BEFORE UPDATE OR DELETE ON public.company_desktop_ui_snapshots
    FOR EACH ROW EXECUTE FUNCTION public.company_desktop_observation_immutable_guard();

CREATE TABLE public.company_desktop_actions (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    action_id UUID NOT NULL,
    run_id UUID NOT NULL,
    adapter_id UUID NOT NULL,
    adapter_generation BIGINT NOT NULL,
    frame_id UUID,
    snapshot_id UUID,
    operation TEXT NOT NULL,
    binding_digest TEXT NOT NULL,
    request_digest TEXT NOT NULL,
    postcondition_digest TEXT,
    safe_mode_generation BIGINT NOT NULL,
    state TEXT NOT NULL,
    state_version BIGINT NOT NULL DEFAULT 1,
    claim_generation BIGINT NOT NULL DEFAULT 0,
    claim_token_digest TEXT,
    claimed_at TIMESTAMPTZ,
    outcome TEXT,
    result_digest TEXT,
    post_frame_id UUID,
    post_snapshot_id UUID,
    latest_receipt_id UUID,
    idempotency_key TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    settled_at TIMESTAMPTZ,
    PRIMARY KEY(company_id,action_id),
    UNIQUE(company_id,idempotency_key),
    CONSTRAINT company_desktop_actions_run_fk
        FOREIGN KEY(company_id,run_id) REFERENCES public.agent_runs_stored(company_id,id) ON DELETE CASCADE,
    CONSTRAINT company_desktop_actions_adapter_fk
        FOREIGN KEY(company_id,adapter_id,adapter_generation)
        REFERENCES public.company_desktop_adapters(company_id,adapter_id,generation) ON DELETE RESTRICT,
    CONSTRAINT company_desktop_actions_frame_fk
        FOREIGN KEY(company_id,frame_id) REFERENCES public.company_desktop_frames(company_id,frame_id) ON DELETE RESTRICT,
    CONSTRAINT company_desktop_actions_snapshot_fk
        FOREIGN KEY(company_id,snapshot_id) REFERENCES public.company_desktop_ui_snapshots(company_id,snapshot_id) ON DELETE RESTRICT,
    CONSTRAINT company_desktop_actions_post_frame_fk
        FOREIGN KEY(company_id,post_frame_id) REFERENCES public.company_desktop_frames(company_id,frame_id) ON DELETE RESTRICT,
    CONSTRAINT company_desktop_actions_post_snapshot_fk
        FOREIGN KEY(company_id,post_snapshot_id) REFERENCES public.company_desktop_ui_snapshots(company_id,snapshot_id) ON DELETE RESTRICT,
    CONSTRAINT company_desktop_actions_receipt_fk
        FOREIGN KEY(company_id,latest_receipt_id)
        REFERENCES public.governance_events_stored(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_desktop_actions_operation_chk CHECK (
        operation IN ('click','double_click','move','scroll','type_text','key','focus_node','set_value')
    ),
    CONSTRAINT company_desktop_actions_state_chk CHECK (
        state IN ('prepared','claimed','settled','reconcile_required','cancelled')
    ),
    CONSTRAINT company_desktop_actions_outcome_chk CHECK (
        outcome IS NULL OR outcome IN ('success','error','cancelled','unknown')
    ),
    CONSTRAINT company_desktop_actions_digest_chk CHECK (
        binding_digest ~ '^sha256:[0-9a-f]{64}$'
        AND request_digest ~ '^sha256:[0-9a-f]{64}$'
        AND (postcondition_digest IS NULL OR postcondition_digest ~ '^sha256:[0-9a-f]{64}$')
        AND (claim_token_digest IS NULL OR claim_token_digest ~ '^sha256:[0-9a-f]{64}$')
        AND (result_digest IS NULL OR result_digest ~ '^sha256:[0-9a-f]{64}$')
    ),
    CONSTRAINT company_desktop_actions_generation_chk CHECK (
        adapter_generation>0 AND safe_mode_generation>=0 AND state_version>0 AND claim_generation>=0
    ),
    CONSTRAINT company_desktop_actions_identity_chk CHECK (
        frame_id IS NOT NULL OR snapshot_id IS NOT NULL
    ),
    CONSTRAINT company_desktop_actions_claim_chk CHECK (
        (state='prepared' AND claim_generation=0 AND claim_token_digest IS NULL AND claimed_at IS NULL)
        OR
        (state<>'prepared' AND claim_generation>0 AND claim_token_digest IS NOT NULL AND claimed_at IS NOT NULL)
    ),
    CONSTRAINT company_desktop_actions_settlement_chk CHECK (
        (state IN ('prepared','claimed') AND outcome IS NULL AND settled_at IS NULL)
        OR
        (state IN ('settled','reconcile_required','cancelled') AND outcome IS NOT NULL AND settled_at IS NOT NULL)
    ),
    CONSTRAINT company_desktop_actions_idempotency_chk CHECK (
        idempotency_key=btrim(idempotency_key) AND idempotency_key<>'' AND char_length(idempotency_key)<=256
    )
);

ALTER TABLE public.company_desktop_adapters ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_desktop_frames ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_desktop_ui_snapshots ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_desktop_actions ENABLE ROW LEVEL SECURITY;

CREATE POLICY company_isolation ON public.company_desktop_adapters
    USING (company_id=public.app_current_company_id()) WITH CHECK (company_id=public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_desktop_frames
    USING (company_id=public.app_current_company_id()) WITH CHECK (company_id=public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_desktop_ui_snapshots
    USING (company_id=public.app_current_company_id()) WITH CHECK (company_id=public.app_current_company_id());
CREATE POLICY company_isolation ON public.company_desktop_actions
    USING (company_id=public.app_current_company_id()) WITH CHECK (company_id=public.app_current_company_id());

REVOKE ALL ON public.company_desktop_adapters FROM PUBLIC;
REVOKE ALL ON public.company_desktop_frames FROM PUBLIC;
REVOKE ALL ON public.company_desktop_ui_snapshots FROM PUBLIC;
REVOKE ALL ON public.company_desktop_actions FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT,UPDATE ON public.company_desktop_adapters TO hsm_company_runtime;
        GRANT SELECT,INSERT ON public.company_desktop_frames TO hsm_company_runtime;
        GRANT UPDATE(is_current) ON public.company_desktop_frames TO hsm_company_runtime;
        GRANT SELECT,INSERT ON public.company_desktop_ui_snapshots TO hsm_company_runtime;
        GRANT UPDATE(is_current) ON public.company_desktop_ui_snapshots TO hsm_company_runtime;
        GRANT SELECT,INSERT,UPDATE ON public.company_desktop_actions TO hsm_company_runtime;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_desktop_adapters TO hsm_company_readonly;
        GRANT SELECT ON public.company_desktop_frames TO hsm_company_readonly;
        GRANT SELECT ON public.company_desktop_ui_snapshots TO hsm_company_readonly;
        GRANT SELECT ON public.company_desktop_actions TO hsm_company_readonly;
    END IF;
END;
$$;

COMMENT ON TABLE public.company_desktop_actions IS
    'High-risk desktop effects bound to immutable observation identity, adapter generation, safe-mode generation, claim, and settlement receipts.';
