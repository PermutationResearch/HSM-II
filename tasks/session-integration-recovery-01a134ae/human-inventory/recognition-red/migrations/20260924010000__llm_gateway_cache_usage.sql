-- Record provider-reported prompt-cache usage beside each gateway completion.
-- NULL means the provider did not supply that counter; it is not a zero.
ALTER TABLE llm_gateway_events
    ADD COLUMN IF NOT EXISTS cached_input_tokens INTEGER,
    ADD COLUMN IF NOT EXISTS cache_creation_input_tokens INTEGER;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conrelid='public.llm_gateway_events'::regclass
           AND conname='llm_gateway_events_cached_input_tokens_nonnegative'
    ) THEN
        ALTER TABLE public.llm_gateway_events
            ADD CONSTRAINT llm_gateway_events_cached_input_tokens_nonnegative
            CHECK (cached_input_tokens IS NULL OR cached_input_tokens >= 0);
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conrelid='public.llm_gateway_events'::regclass
           AND conname='llm_gateway_events_cache_creation_input_tokens_nonnegative'
    ) THEN
        ALTER TABLE public.llm_gateway_events
            ADD CONSTRAINT llm_gateway_events_cache_creation_input_tokens_nonnegative
            CHECK (cache_creation_input_tokens IS NULL OR cache_creation_input_tokens >= 0);
    END IF;
END $$;

-- Keep the original function signature for existing executables and callers.
-- New runtimes use this overload so cache counters are written atomically with
-- the same tenant-scoped, append-only gateway receipt.
CREATE OR REPLACE FUNCTION public.company_record_llm_gateway_event_with_cache(
    p_company_id UUID,p_thread_id UUID,p_task_id UUID,p_run_id UUID,p_model TEXT,
    p_prompt_tokens INTEGER,p_cached_input_tokens INTEGER,
    p_cache_creation_input_tokens INTEGER,p_completion_tokens INTEGER,
    p_total_tokens INTEGER,p_cost_usd NUMERIC,p_latency_ms BIGINT,
    p_key_mode TEXT,p_api_token_sha256 TEXT
) RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE event_id UUID:=gen_random_uuid();
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF p_run_id IS NULL OR btrim(COALESCE(p_model,''))=''
       OR char_length(p_model)>500
       OR p_prompt_tokens<0 OR p_completion_tokens<0 OR p_total_tokens<0
       OR p_total_tokens<p_prompt_tokens+p_completion_tokens
       OR p_cached_input_tokens<0
       OR p_cache_creation_input_tokens<0
       OR p_latency_ms<0 OR p_cost_usd<0
       OR lower(p_cost_usd::text) IN ('nan','infinity','-infinity')
       OR p_key_mode NOT IN ('platform','byo')
       OR (p_api_token_sha256 IS NOT NULL AND p_api_token_sha256!~'^[0-9a-f]{64}$') THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid gateway completion receipt';
    END IF;
    IF p_task_id IS NOT NULL AND NOT EXISTS(
        SELECT 1 FROM public.agent_runs run
         WHERE run.company_id=p_company_id AND run.task_id=p_task_id AND run.id=p_run_id
    ) THEN
        RAISE EXCEPTION USING ERRCODE='23503',MESSAGE='gateway completion run identity mismatch';
    END IF;
    INSERT INTO public.llm_gateway_events(
        id,company_id,thread_id,task_id,run_id,provider,model,
        prompt_tokens,cached_input_tokens,cache_creation_input_tokens,
        completion_tokens,total_tokens,cost_usd,latency_ms,
        key_mode,api_token_sha256,promotion_evidence_trusted
    ) VALUES(
        event_id,p_company_id,p_thread_id,p_task_id,p_run_id,'openrouter',p_model,
        p_prompt_tokens,p_cached_input_tokens,p_cache_creation_input_tokens,
        p_completion_tokens,p_total_tokens,p_cost_usd,p_latency_ms,
        p_key_mode,p_api_token_sha256,
        p_task_id IS NOT NULL AND p_cost_usd IS NOT NULL
    );
    RETURN event_id;
END $$;

REVOKE ALL ON FUNCTION public.company_record_llm_gateway_event_with_cache(
    UUID,UUID,UUID,UUID,TEXT,INTEGER,INTEGER,INTEGER,INTEGER,INTEGER,NUMERIC,BIGINT,TEXT,TEXT
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_record_llm_gateway_event_with_cache(
    UUID,UUID,UUID,UUID,TEXT,INTEGER,INTEGER,INTEGER,INTEGER,INTEGER,NUMERIC,BIGINT,TEXT,TEXT
) TO hsm_company_executor;
