-- Admit the exact authored reconciliation receipt in bounded replay lookup.
-- CREATE OR REPLACE preserves existing migration-owner ownership and ACLs.
CREATE OR REPLACE FUNCTION company_review_lookup_governance_receipt(
    p_company_id UUID,p_action TEXT,p_subject_type TEXT,p_subject_id TEXT)
RETURNS TABLE(receipt_id UUID,receipt_payload JSONB)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'review receipt lookup requires an exact signed tenant context';
    END IF;
    IF p_action NOT IN (
           'review_finding_outcome_recorded',
           'review_policy_candidate_proposed',
           'review_policy_promoted',
           'review_policy_rolled_back',
           'authored_tool_effect_reconciled'
       )
       OR p_subject_type IS NULL OR length(btrim(p_subject_type)) NOT BETWEEN 1 AND 128
       OR p_subject_id IS NULL OR length(btrim(p_subject_id)) NOT BETWEEN 1 AND 256 THEN
        RAISE EXCEPTION 'review receipt lookup key is not bounded';
    END IF;
    RETURN QUERY
    SELECT event.id,event.payload
      FROM public.governance_events_stored event
     WHERE event.company_id=p_company_id
       AND event.action=p_action
       AND event.subject_type=p_subject_type
       AND event.subject_id=p_subject_id
       AND event.origin='system'
     ORDER BY event.created_at,event.id
     LIMIT 1;
END $$;
