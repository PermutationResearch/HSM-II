-- Durable per-event intake; no network/Beads effects occur in a world transaction.
CREATE TABLE public.company_world_repair_enrollment (
 company_id UUID PRIMARY KEY REFERENCES public.companies(id) ON DELETE CASCADE,
 workspace_id TEXT NOT NULL CHECK(length(workspace_id) BETWEEN 1 AND 200),
 ledger_path TEXT NOT NULL CHECK(length(ledger_path) BETWEEN 1 AND 2000),
 observe BOOLEAN NOT NULL DEFAULT false, publish BOOLEAN NOT NULL DEFAULT false,
 unattended BOOLEAN NOT NULL DEFAULT false, decided_by TEXT NOT NULL,
 updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
 -- The reviewed unattended grant may remain while publication is paused.
 -- Admission independently requires current observe AND publish.
 CHECK(NOT publish OR observe)
);
CREATE TABLE public.company_world_failure_context (
 company_id UUID NOT NULL, source_event_id UUID NOT NULL,
 context JSONB NOT NULL, fingerprint TEXT NOT NULL CHECK(fingerprint ~ '^[0-9a-f]{64}$'),
 created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
 PRIMARY KEY(company_id,source_event_id),
 FOREIGN KEY(company_id,source_event_id) REFERENCES public.company_world_events(company_id,id)
);
CREATE TABLE public.company_world_repair_episodes (
 id UUID PRIMARY KEY DEFAULT gen_random_uuid(), company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
 name TEXT NOT NULL, failed_version_id UUID NOT NULL, fingerprint TEXT NOT NULL,
 stage TEXT NOT NULL DEFAULT 'queued' CHECK(stage IN ('queued','publishing','published','awaiting_human','accepted','verified','verification_failed','reconciliation_required','closed','disposition')),
 occurrence_count BIGINT NOT NULL DEFAULT 1, generation BIGINT NOT NULL DEFAULT 1,
 task_id UUID NULL, bead_id TEXT NULL, candidate_version_id UUID NULL,
 regression_index INTEGER NULL CHECK(regression_index >= 0), verification_id UUID NULL,
 verifier_run_id UUID NULL, last_error TEXT NULL,
 created_at TIMESTAMPTZ NOT NULL DEFAULT now(), updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
 UNIQUE(company_id,id), FOREIGN KEY(company_id,failed_version_id) REFERENCES public.company_world_versions(company_id,id),
 FOREIGN KEY(company_id,candidate_version_id) REFERENCES public.company_world_versions(company_id,id),
 FOREIGN KEY(company_id,task_id) REFERENCES public.tasks(company_id,id)
);
CREATE UNIQUE INDEX company_world_repair_active_fingerprint ON public.company_world_repair_episodes(company_id,name,failed_version_id,fingerprint) WHERE stage NOT IN ('closed','disposition');
CREATE TABLE public.company_world_repair_intake (
 company_id UUID NOT NULL, source_event_id UUID NOT NULL,
 disposition TEXT NOT NULL DEFAULT 'pending', episode_id UUID NULL,
 created_at TIMESTAMPTZ NOT NULL DEFAULT now(), handled_at TIMESTAMPTZ NULL,
 PRIMARY KEY(company_id,source_event_id),
 FOREIGN KEY(company_id,source_event_id) REFERENCES public.company_world_events(company_id,id),
 FOREIGN KEY(company_id,episode_id) REFERENCES public.company_world_repair_episodes(company_id,id)
);
CREATE TABLE public.company_world_repair_publications (
 id UUID PRIMARY KEY DEFAULT gen_random_uuid(), company_id UUID NOT NULL, episode_id UUID NOT NULL,
 external_ref TEXT NOT NULL, payload JSONB NOT NULL, payload_sha256 TEXT NOT NULL,
 lease_id UUID NOT NULL DEFAULT gen_random_uuid(), lease_until TIMESTAMPTZ NOT NULL DEFAULT now()+interval '2 minutes',
 status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','observed','ambiguous')),
 bead_id TEXT NULL, observation JSONB NULL, created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
 UNIQUE(company_id,episode_id), UNIQUE(company_id,external_ref),
 FOREIGN KEY(company_id,episode_id) REFERENCES public.company_world_repair_episodes(company_id,id)
);
CREATE TABLE public.company_world_repair_verifications (
 id UUID PRIMARY KEY DEFAULT gen_random_uuid(), company_id UUID NOT NULL, episode_id UUID NOT NULL,
 candidate_version_id UUID NOT NULL, generation BIGINT NOT NULL,
 report JSONB NOT NULL, report_sha256 TEXT NOT NULL, passed BOOLEAN NOT NULL,
 head_snapshot JSONB NOT NULL, created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
 UNIQUE(company_id,id), FOREIGN KEY(company_id,episode_id) REFERENCES public.company_world_repair_episodes(company_id,id)
);
-- Every committed failure is delivered, including expression/unenrolled incidents.
CREATE FUNCTION public.company_world_failure_intake() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 IF NEW.kind='call_failed' THEN
   INSERT INTO public.company_world_repair_intake(company_id,source_event_id) VALUES(NEW.company_id,NEW.id);
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER company_world_failure_intake AFTER INSERT ON public.company_world_events
 FOR EACH ROW EXECUTE FUNCTION public.company_world_failure_intake();
DO $$ DECLARE t TEXT; BEGIN
 FOREACH t IN ARRAY ARRAY['company_world_repair_enrollment','company_world_failure_context','company_world_repair_episodes','company_world_repair_intake','company_world_repair_publications','company_world_repair_verifications'] LOOP
  EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY',t);
  EXECUTE format('ALTER TABLE public.%I FORCE ROW LEVEL SECURITY',t);
  EXECUTE format('CREATE POLICY tenant_isolation ON public.%I USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id())',t);
  EXECUTE format('REVOKE ALL ON public.%I FROM PUBLIC',t);
  IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN EXECUTE format('GRANT SELECT, INSERT, UPDATE ON public.%I TO hsm_company_runtime',t); END IF;
  IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN EXECUTE format('GRANT SELECT ON public.%I TO hsm_company_readonly',t); END IF;
 END LOOP;
END $$;
CREATE TRIGGER company_human_only_decider BEFORE INSERT OR UPDATE ON public.company_world_repair_enrollment
 FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('decided_by');

ALTER TABLE public.company_world_events DROP CONSTRAINT company_world_events_kind_check;
ALTER TABLE public.company_world_events ADD CONSTRAINT company_world_events_kind_check CHECK(kind IN ('requested','proposed','accepted','rejected','rolled_back','retired','called','call_failed','undone','repair_queued','repair_published','repair_candidate','repair_verified','repair_closed','repair_disposition','repair_reconciliation'));
CREATE TRIGGER company_world_failure_context_append_only BEFORE UPDATE OR DELETE ON public.company_world_failure_context FOR EACH ROW EXECUTE FUNCTION public.company_world_events_forbid_mutation();
CREATE TRIGGER company_world_repair_verification_append_only BEFORE UPDATE OR DELETE ON public.company_world_repair_verifications FOR EACH ROW EXECUTE FUNCTION public.company_world_events_forbid_mutation();
