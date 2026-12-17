-- Repair the policy-result contributor list: `||` binds tighter than `->>`.
--
-- WHAT WAS BROKEN. `company_extension_effect_compose_policy_result` built each
-- policy contributor label as
--
--     to_jsonb('policy:' || advice.value->>'policyExtensionId' || '@' || ...)
--
-- In PostgreSQL `||` binds *tighter* than `->>`, so that parses as
-- `('policy:' || advice.value) ->> 'policyExtensionId'`, not as the intended
-- concatenation of the extracted text. `advice.value` is JSONB, so the leading
-- untyped literal is resolved as JSONB too and the planner tries to parse
-- `policy:` as JSON -- SQLSTATE 22P02, `Token "policy" is invalid`.
--
-- The bug fires only when `challenge.policy_advice` is a non-empty array, which
-- is exactly the case every governed extension-effect prepare hits, so the whole
-- policy-authorization path failed closed. The neighbouring branch already writes
-- `to_jsonb('human'::TEXT)`, which is why the asymmetry is easy to miss on review.
--
-- The fix is to parenthesise both `->>` extractions so they are evaluated before
-- the concatenation. Nothing else in the body changes; it is reproduced verbatim
-- from 20260812040000 so the two can be diffed against each other.

CREATE OR REPLACE FUNCTION public.company_extension_effect_compose_policy_result(
    p_company_id UUID,
    p_challenge_id UUID,
    p_human_decision TEXT
) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER STABLE
SET search_path=pg_catalog,public
AS $$
DECLARE
    challenge public.company_extension_effect_policy_challenges%ROWTYPE;
    decision TEXT;
    contributors JSONB := '[]'::JSONB;
    reason_codes JSONB := '[]'::JSONB;
BEGIN
    IF p_human_decision NOT IN ('not_required','pending','approved','denied') THEN
        RAISE EXCEPTION USING ERRCODE='22023',
            MESSAGE='extension effect human policy decision is invalid';
    END IF;
    SELECT challenge_row.* INTO challenge
      FROM public.company_extension_effect_policy_challenges challenge_row
     WHERE challenge_row.company_id=p_company_id
       AND challenge_row.challenge_id=p_challenge_id
       AND challenge_row.policy_advice IS NOT NULL
       AND challenge_row.policy_advice_digest IS NOT NULL;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='extension effect policy result requires bound challenge advice';
    END IF;
    SELECT COALESCE(jsonb_agg(contributor ORDER BY source_order), '[]'::JSONB)
      INTO contributors
      FROM (
          SELECT source_order,to_jsonb(contributor) AS contributor
            FROM (VALUES
                (1,'core',challenge.core_decision),
                (2,'tenant',challenge.tenant_decision),
                (3,'extension',challenge.extension_requirement),
                (4,'task',challenge.task_decision)
            ) authoritative(source_order,contributor,source_decision)
           WHERE source_decision<>'allow'
          UNION ALL
          SELECT 10+advice.ordinality::INTEGER,
                 to_jsonb('policy:' || (advice.value->>'policyExtensionId') || '@' ||
                          (advice.value->>'policyExtensionVersion'))
            FROM jsonb_array_elements(challenge.policy_advice)
                 WITH ORDINALITY advice(value,ordinality)
          UNION ALL
          SELECT 1000000,to_jsonb('human'::TEXT)
           WHERE p_human_decision<>'not_required'
      ) sources;
    SELECT COALESCE(jsonb_agg(to_jsonb(reason) ORDER BY reason COLLATE "C"),'[]'::JSONB)
      INTO reason_codes
      FROM (
          SELECT DISTINCT reason.value#>>'{}' AS reason
            FROM jsonb_array_elements(challenge.policy_advice) advice,
                 jsonb_array_elements(advice->'reasonCodes') reason
      ) reasons;
    decision := CASE
        WHEN challenge.core_decision='deny'
          OR challenge.tenant_decision='deny'
          OR challenge.extension_requirement='deny'
          OR challenge.task_decision='deny'
          OR EXISTS (SELECT 1 FROM jsonb_array_elements(challenge.policy_advice) advice
                      WHERE advice->>'decision'='deny')
          OR p_human_decision='denied' THEN 'deny'
        WHEN (challenge.core_decision='require_human_approval'
          OR challenge.tenant_decision='require_human_approval'
          OR challenge.extension_requirement='require_human_approval'
          OR challenge.task_decision='require_human_approval'
          OR EXISTS (SELECT 1 FROM jsonb_array_elements(challenge.policy_advice) advice
                      WHERE advice->>'decision'='require_human_approval'))
          AND p_human_decision<>'approved' THEN 'require_human_approval'
        ELSE 'allow' END;
    RETURN jsonb_build_object(
        'schema','hsm.extension.policy_result.v1','decision',decision,
        'humanDecision',p_human_decision,'inputDigest',challenge.policy_input_digest,
        'adviceDigest',challenge.policy_advice_digest,
        'contributors',contributors,'reasonCodes',reason_codes
    );
END;
$$;
