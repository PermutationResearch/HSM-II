-- VCS broker startup-recovery attestation (bead
-- hsm-vcs-broker-hardening-followups-mdo, item 1).
--
-- The startup-recovery functions in 20260717000000 settle publication state
-- WITHOUT calling company_vcs_workspace_assert_capability. That is deliberate:
-- recovery runs after a crash, by which time the 15-minute workspace
-- capability is normally expired, so re-asserting it would refuse legitimate
-- reconciliation. The identity tuple (company, request, content_digest,
-- successor_device, successor_inode) is pinned by every recovery UPDATE, and
-- there is no INSERT path, so a recovery call can only advance a row that was
-- already admitted under a valid capability at prepare time — it can never
-- fabricate a publication or cross identities.
--
-- What was missing is a POSITIVE attestation that a mutation is happening
-- inside a genuine startup-recovery window rather than being called ad hoc by
-- any holder of the broker role. VcsBrokerRecoverySession::acquire takes a
-- session-scoped advisory lock (namespace 0x48534d56 = "HSMV", id 0x4252424f =
-- "BROK" truncated) on the connection that then runs every recovery function.
-- This migration makes the recovery functions REQUIRE that their calling
-- session holds that exact advisory lock, so the "broker-attested startup
-- marker" is enforced in SQL: a broker-role call outside a recovery session
-- (no lock held) is refused, closing the ad-hoc-mutation gap.
--
-- Forward migration only: 20260717000000 is already applied and sqlx-checksummed;
-- this replaces the three functions in place via CREATE OR REPLACE.

-- The advisory-lock key the Rust recovery session holds. Keep in sync with
-- VCS_BROKER_RECOVERY_LOCK_NAMESPACE / _ID in src/company_os/vcs_broker.rs.
CREATE OR REPLACE FUNCTION company_vcs_broker_assert_recovery_session()
RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- pg_try_advisory_lock(int4, int4) records a two-key advisory lock as
    -- classid = first key, objid = second key, held by this backend's pid.
    IF NOT EXISTS (
        SELECT 1 FROM pg_locks
         WHERE locktype = 'advisory'
           AND classid = 1213418838   -- 0x48534D56 "HSMV"
           AND objid   = 1112690507   -- 0x42524F4B "BROK"
           AND objsubid = 2           -- two-key advisory lock form
           AND pid     = pg_backend_pid()
           AND granted
    ) THEN
        RAISE EXCEPTION 'VCS broker recovery mutation requires an active startup-recovery session'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
END;
$$;

ALTER FUNCTION company_vcs_broker_assert_recovery_session()
    OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_assert_recovery_session() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_assert_recovery_session() TO hsm_vcs_broker;

COMMENT ON FUNCTION company_vcs_broker_assert_recovery_session() IS
    'Fails unless the calling session holds the VCS broker startup-recovery '
    'advisory lock. The recovery-path attestation that replaces the workspace '
    'capability recheck (which is normally expired by crash-recovery time). '
    'The write-admission path still reasserts the exact scoped capability; '
    'recovery is its documented, bounded, identity-pinned exception.';

CREATE OR REPLACE FUNCTION company_vcs_broker_recovery_record_published(
    p_company_id UUID, p_request_id UUID, p_content_digest TEXT,
    p_successor_device BIGINT, p_successor_inode BIGINT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_broker_assert_recovery_session();
    UPDATE public.company_vcs_broker_publications
       SET state='published', updated_at=now(), last_error_class=NULL
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND content_digest=p_content_digest
       AND successor_device=p_successor_device
       AND successor_inode=p_successor_inode
       AND (
           state IN ('prepared', 'reconciliation_required')
           OR (state='commit_outcome_unverified'
               AND last_error_class='published_commit_outcome_unverified')
       );
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_broker_publication_events
        (company_id, request_id, sequence, kind, evidence)
    SELECT p_company_id, p_request_id, COALESCE(MAX(sequence), 0) + 1,
           'published',
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_publication_event.v1',
               'recovered_at_startup', true
           )
     FROM public.company_vcs_broker_publication_events
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND NOT EXISTS (
           SELECT 1 FROM public.company_vcs_broker_publication_events existing
            WHERE existing.company_id=p_company_id
              AND existing.request_id=p_request_id
              AND existing.kind='published'
       );
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_recovery_complete(
    p_company_id UUID, p_request_id UUID, p_content_digest TEXT,
    p_successor_device BIGINT, p_successor_inode BIGINT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_broker_assert_recovery_session();
    UPDATE public.company_vcs_broker_publications
       SET state='completed', updated_at=now(), completed_at=now(),
           last_error_class=NULL
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND content_digest=p_content_digest
       AND successor_device=p_successor_device
       AND successor_inode=p_successor_inode
       AND (
           state='published'
           OR (state='commit_outcome_unverified'
               AND last_error_class='completed_commit_outcome_unverified')
       );
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_broker_publication_events
        (company_id, request_id, sequence, kind, evidence)
    SELECT p_company_id, p_request_id, COALESCE(MAX(sequence), 0) + 1,
           'completed',
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_publication_event.v1',
               'recovered_at_startup', true
           )
     FROM public.company_vcs_broker_publication_events
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND NOT EXISTS (
           SELECT 1 FROM public.company_vcs_broker_publication_events existing
            WHERE existing.company_id=p_company_id
              AND existing.request_id=p_request_id
              AND existing.kind='completed'
       );
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_recovery_mark_reconciliation(
    p_company_id UUID, p_request_id UUID, p_content_digest TEXT,
    p_successor_device BIGINT, p_successor_inode BIGINT,
    p_error_class TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_broker_assert_recovery_session();
    IF p_error_class !~ '^[a-z0-9_]{1,128}$' THEN
        RAISE EXCEPTION 'invalid VCS broker recovery error class';
    END IF;
    UPDATE public.company_vcs_broker_publications
       SET state='reconciliation_required', updated_at=now(),
           completed_at=NULL, last_error_class=p_error_class
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND content_digest=p_content_digest
       AND successor_device=p_successor_device
       AND successor_inode=p_successor_inode
       AND state IN ('prepared', 'published', 'commit_outcome_unverified');
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_broker_publication_events
        (company_id, request_id, sequence, kind, error_class, evidence)
    SELECT p_company_id, p_request_id, COALESCE(MAX(sequence), 0) + 1,
           'reconciliation_required', p_error_class,
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_publication_event.v1',
               'recovered_at_startup', true
           )
      FROM public.company_vcs_broker_publication_events
     WHERE company_id=p_company_id AND request_id=p_request_id;
END;
$$;

-- Re-affirm the exact grants for the replaced functions (CREATE OR REPLACE
-- preserves them, but state them so this migration is self-describing and a
-- future audit sees the intended posture in one place).
ALTER FUNCTION company_vcs_broker_recovery_record_published(UUID, UUID, TEXT, BIGINT, BIGINT)
    OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_recovery_complete(UUID, UUID, TEXT, BIGINT, BIGINT)
    OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_recovery_mark_reconciliation(UUID, UUID, TEXT, BIGINT, BIGINT, TEXT)
    OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_recovery_record_published(UUID, UUID, TEXT, BIGINT, BIGINT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_recovery_complete(UUID, UUID, TEXT, BIGINT, BIGINT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_recovery_mark_reconciliation(UUID, UUID, TEXT, BIGINT, BIGINT, TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_recovery_record_published(UUID, UUID, TEXT, BIGINT, BIGINT) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_recovery_complete(UUID, UUID, TEXT, BIGINT, BIGINT) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_recovery_mark_reconciliation(UUID, UUID, TEXT, BIGINT, BIGINT, TEXT) TO hsm_vcs_broker;

-- Correct the overstated invariant. The "every mutation reasserts the exact
-- scoped capability" claim applies to the WRITE-ADMISSION path; startup
-- recovery is its documented, advisory-lock-attested, identity-pinned
-- exception.
COMMENT ON FUNCTION company_vcs_broker_recovery_record_published(UUID, UUID, TEXT, BIGINT, BIGINT) IS
    'Startup-recovery only: advances an already-admitted publication to '
    'published. Requires an active recovery session (advisory lock) instead '
    'of the workspace capability, which is normally expired by recovery time. '
    'Identity-pinned; no INSERT path.';
COMMENT ON FUNCTION company_vcs_broker_recovery_complete(UUID, UUID, TEXT, BIGINT, BIGINT) IS
    'Startup-recovery only: advances an already-admitted publication to '
    'completed under an active recovery session. See '
    'company_vcs_broker_recovery_record_published.';
COMMENT ON FUNCTION company_vcs_broker_recovery_mark_reconciliation(UUID, UUID, TEXT, BIGINT, BIGINT, TEXT) IS
    'Startup-recovery only: flags an already-admitted publication for '
    'reconciliation under an active recovery session. See '
    'company_vcs_broker_recovery_record_published.';
