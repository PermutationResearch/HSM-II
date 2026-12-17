-- Scheduler-family event ledgers already validate snapshot shape and their
-- shared replay dispatcher checks identity while reducing history.  Enforce
-- the same tenant/aggregate identity at the append boundary so privileged or
-- trigger-bypassed writers cannot poison an immutable stream first.

ALTER TABLE public.company_automation_job_events
    ADD CONSTRAINT company_automation_job_events_snapshot_identity_chk
    CHECK (
        public.company_replay_snapshot_identity_matches(
            snapshot, company_id, job_id, 'id'
        )
        AND public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, job_id, 'id'
        )
    );

ALTER TABLE public.company_runtime_daemon_events
    ADD CONSTRAINT company_runtime_daemon_events_snapshot_identity_chk
    CHECK (
        public.company_replay_snapshot_identity_matches(
            snapshot, company_id, daemon_id, 'id'
        )
        AND public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, daemon_id, 'id'
        )
    );

ALTER TABLE public.company_trigger_subscription_events
    ADD CONSTRAINT company_trigger_subscription_events_snapshot_identity_chk
    CHECK (
        public.company_replay_snapshot_identity_matches(
            snapshot, company_id, subscription_id, 'id'
        )
        AND public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, subscription_id, 'id'
        )
    );

ALTER TABLE public.company_review_annotation_events
    ADD CONSTRAINT company_review_annotation_events_snapshot_identity_chk
    CHECK (
        public.company_replay_snapshot_identity_matches(
            snapshot, company_id, annotation_id, 'id'
        )
        AND public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, annotation_id, 'id'
        )
    );

ALTER TABLE public.company_dri_assignment_events
    ADD CONSTRAINT company_dri_assignment_events_snapshot_identity_chk
    CHECK (
        public.company_replay_snapshot_identity_matches(
            snapshot, company_id, dri_assignment_id, 'id'
        )
        AND public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, dri_assignment_id, 'id'
        )
    );

ALTER TABLE public.company_agent_squad_events
    ADD CONSTRAINT company_agent_squad_events_snapshot_identity_chk
    CHECK (
        public.company_replay_snapshot_identity_matches(
            snapshot, company_id, squad_id, 'id'
        )
        AND public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, squad_id, 'id'
        )
    );

ALTER TABLE public.company_agent_squad_member_events
    ADD CONSTRAINT company_agent_squad_member_events_snapshot_identity_chk
    CHECK (
        public.company_replay_snapshot_identity_matches(
            snapshot, company_id, squad_member_id, 'id'
        )
        AND public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, squad_member_id, 'id'
        )
    );

COMMENT ON CONSTRAINT company_automation_job_events_snapshot_identity_chk
    ON public.company_automation_job_events IS
    'Every scheduler snapshot must carry the event tenant and job identity.';
COMMENT ON CONSTRAINT company_runtime_daemon_events_snapshot_identity_chk
    ON public.company_runtime_daemon_events IS
    'Every scheduler snapshot must carry the event tenant and daemon identity.';
COMMENT ON CONSTRAINT company_trigger_subscription_events_snapshot_identity_chk
    ON public.company_trigger_subscription_events IS
    'Every scheduler snapshot must carry the event tenant and subscription identity.';
COMMENT ON CONSTRAINT company_review_annotation_events_snapshot_identity_chk
    ON public.company_review_annotation_events IS
    'Every review snapshot must carry the event tenant and annotation identity.';
COMMENT ON CONSTRAINT company_dri_assignment_events_snapshot_identity_chk
    ON public.company_dri_assignment_events IS
    'Every DRI snapshot must carry the event tenant and assignment identity.';
COMMENT ON CONSTRAINT company_agent_squad_events_snapshot_identity_chk
    ON public.company_agent_squad_events IS
    'Every squad snapshot must carry the event tenant and squad identity.';
COMMENT ON CONSTRAINT company_agent_squad_member_events_snapshot_identity_chk
    ON public.company_agent_squad_member_events IS
    'Every squad-member snapshot must carry the event tenant and member identity.';
