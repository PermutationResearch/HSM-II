-- Active jobs are owned by one server instance. Legacy ownerless rows are
-- deliberately left unclaimed: absence from this server's RAM is not death.
ALTER TABLE public.company_os_background_jobs
    ADD COLUMN owner_instance_id UUID,
    ADD COLUMN lease_expires_at TIMESTAMPTZ,
    ADD CONSTRAINT background_job_owner_lease_pair
        CHECK ((owner_instance_id IS NULL) = (lease_expires_at IS NULL));
CREATE INDEX company_os_background_jobs_expired_owner
    ON public.company_os_background_jobs(company_id, lease_expires_at)
    WHERE state IN ('scheduled','running') AND owner_instance_id IS NOT NULL;
