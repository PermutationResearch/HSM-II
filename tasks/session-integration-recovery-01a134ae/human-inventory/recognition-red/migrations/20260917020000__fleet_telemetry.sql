-- Fleet telemetry: what opted-in installs report to a collector instance.
--
-- Global (not tenant-scoped): an install is a machine running Company OS,
-- not a company. Rows carry only the hsm.telemetry.v1 envelope the client
-- sends — versions, OS, health counters, error counts — never prompts,
-- memory, or content; the envelope schema is documented in
-- docs/company-os/TELEMETRY.md. fleet_events is append-only; the collector
-- prunes by retention, never rewrites.
CREATE TABLE IF NOT EXISTS fleet_installs (
    install_id text PRIMARY KEY,
    first_seen_at timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz NOT NULL DEFAULT now(),
    app_version text,
    os text,
    arch text,
    "binary" text,
    last_event_type text,
    last_heartbeat jsonb,
    event_count bigint NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS fleet_events (
    id bigserial PRIMARY KEY,
    install_id text NOT NULL REFERENCES fleet_installs(install_id) ON DELETE CASCADE,
    received_at timestamptz NOT NULL DEFAULT now(),
    category text NOT NULL,
    event_type text NOT NULL,
    app_version text,
    envelope jsonb NOT NULL
);

CREATE INDEX IF NOT EXISTS fleet_events_install_received_idx
    ON fleet_events (install_id, received_at DESC);
CREATE INDEX IF NOT EXISTS fleet_events_received_idx
    ON fleet_events (received_at DESC);
CREATE INDEX IF NOT EXISTS fleet_installs_last_seen_idx
    ON fleet_installs (last_seen_at DESC);

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.fleet_installs TO hsm_company_runtime;
        GRANT SELECT, INSERT ON public.fleet_events TO hsm_company_runtime;
        GRANT USAGE, SELECT ON SEQUENCE public.fleet_events_id_seq TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.fleet_installs, public.fleet_events TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT, DELETE ON public.fleet_events TO hsm_company_reconciler;
        GRANT SELECT, UPDATE ON public.fleet_installs TO hsm_company_reconciler;
    END IF;
END $$;
