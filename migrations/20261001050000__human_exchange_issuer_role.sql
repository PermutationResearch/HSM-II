-- The device signature is verified by the human-access handler before this
-- issuer is called. PostgreSQL has no Ed25519 verification in this contract,
-- so the runtime lane must not be able to call the issuer with an arbitrary
-- active device authorization ID. The exchange login assumes this separate
-- capability role only for the signed principal-exchange transaction.

REVOKE EXECUTE ON FUNCTION public.company_human_principal_token_issue(UUID,UUID,TEXT,BIGINT)
    FROM hsm_company_runtime;
REVOKE ALL ON FUNCTION public.company_human_principal_token_issue(UUID,UUID,TEXT,BIGINT)
    FROM PUBLIC;

-- Production roles are cluster-global and provisioned before migrations. A
-- SQLx test owns a disposable database, so a superuser may create the safe
-- NOLOGIN fixture role there, as in the earlier lane migration. Normal
-- migration owners cannot create roles and fail closed if bootstrap is stale.
DO $human_exchange_role$
DECLARE
    sqlx_fixture BOOLEAN := current_database() LIKE '\_sqlx\_test\_%' ESCAPE '\'
        AND EXISTS (SELECT 1 FROM pg_roles WHERE rolname=current_user AND rolsuper);
BEGIN
    IF sqlx_fixture THEN
        PERFORM pg_advisory_xact_lock(hashtext('hsm_company_sqlx_capability_roles'));
        IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_human_exchange') THEN
            EXECUTE 'CREATE ROLE hsm_company_human_exchange NOLOGIN INHERIT '
                || 'NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS';
        END IF;
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM pg_roles WHERE rolname='hsm_company_human_exchange'
          AND NOT rolcanlogin AND rolinherit AND NOT rolsuper
          AND NOT rolcreatedb AND NOT rolcreaterole AND NOT rolreplication
          AND NOT rolbypassrls
    ) THEN
        RAISE EXCEPTION 'safe hsm_company_human_exchange capability role is not provisioned';
    END IF;
END
$human_exchange_role$;

GRANT USAGE ON SCHEMA public TO hsm_company_human_exchange;

-- verify_device_request_tx and the authorization lookup. The issuer locks
-- the membership and authorization rows inside its own SECURITY DEFINER
-- transaction; this role has no UPDATE on either authority.
GRANT SELECT(id,human_identity_id,public_key_base64,status)
    ON public.human_devices TO hsm_company_human_exchange;
GRANT SELECT(id,display_name,status)
    ON public.human_identities TO hsm_company_human_exchange;
GRANT SELECT(id,company_id,human_identity_id,status)
    ON public.company_human_memberships TO hsm_company_human_exchange;
GRANT SELECT(id,company_id,membership_id,device_id,status,expires_at)
    ON public.company_device_authorizations TO hsm_company_human_exchange;

-- A locking device read requires UPDATE privilege on at least one column.
-- last_used_at is the only device column the verifier writes.
GRANT UPDATE(last_used_at) ON public.human_devices
    TO hsm_company_human_exchange;
GRANT INSERT(device_id,nonce,request_digest,issued_at)
    ON public.human_device_request_nonces TO hsm_company_human_exchange;
GRANT INSERT(company_id,actor,action,subject_type,subject_id,payload,origin)
    ON public.governance_events TO hsm_company_human_exchange;
GRANT EXECUTE ON FUNCTION public.company_set_tenant_context(UUID)
    TO hsm_company_human_exchange;
GRANT EXECUTE ON FUNCTION public.company_human_principal_token_issue(UUID,UUID,TEXT,BIGINT)
    TO hsm_company_human_exchange;
