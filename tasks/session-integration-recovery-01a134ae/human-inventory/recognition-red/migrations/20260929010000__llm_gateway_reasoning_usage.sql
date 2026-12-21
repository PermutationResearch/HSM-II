-- Extend the existing gateway cache receipt with billing classes and call order.
-- The 20260924010000 migration already created cached_input_tokens and
-- cache_creation_input_tokens. Preserve that migration and its checksum.
ALTER TABLE public.llm_gateway_events
    ADD COLUMN cache_read_input_tokens INTEGER,
    ADD COLUMN reasoning_output_tokens INTEGER,
    ADD COLUMN call_seq INTEGER,
    ADD CONSTRAINT llm_gateway_events_cache_usage_shape_chk CHECK (
        (cache_read_input_tokens IS NULL OR cache_read_input_tokens >= 0)
        AND (cache_read_input_tokens IS NULL OR cache_read_input_tokens <= prompt_tokens)
        AND (reasoning_output_tokens IS NULL
             OR reasoning_output_tokens BETWEEN 0 AND completion_tokens)
        AND (call_seq IS NULL OR call_seq >= 1)
    );

-- Cache prices per model, so cost can be weighted for any model a company
-- binds. NULL means the price is not recorded; nothing is guessed here.
ALTER TABLE public.model_pricing
    ADD COLUMN cached_input_cost_per_mtok NUMERIC(12,4),
    ADD COLUMN cache_write_cost_per_mtok NUMERIC(12,4),
    ADD CONSTRAINT model_pricing_cache_price_nonnegative_chk CHECK (
        (cached_input_cost_per_mtok IS NULL OR cached_input_cost_per_mtok >= 0)
        AND (cache_write_cost_per_mtok IS NULL OR cache_write_cost_per_mtok >= 0)
    );

-- Keep both earlier recorder signatures. This overload receives the provider
-- cache counters and the transport billing classes in one atomic receipt.
CREATE FUNCTION public.company_record_llm_gateway_event_with_cache(
    p_company_id UUID,p_thread_id UUID,p_task_id UUID,p_run_id UUID,p_model TEXT,
    p_prompt_tokens INTEGER,p_cached_input_tokens INTEGER,
    p_cache_creation_input_tokens INTEGER,p_completion_tokens INTEGER,
    p_total_tokens INTEGER,p_cost_usd NUMERIC,p_latency_ms BIGINT,
    p_key_mode TEXT,p_api_token_sha256 TEXT,
    p_cache_read_input_tokens INTEGER,p_billing_cache_creation_input_tokens INTEGER,
    p_reasoning_output_tokens INTEGER,p_call_seq INTEGER
) RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE event_id UUID:=gen_random_uuid();
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch'; END IF;
    IF p_run_id IS NULL OR btrim(COALESCE(p_model,''))=''
       OR char_length(p_model)>500
       OR p_prompt_tokens<0 OR p_completion_tokens<0 OR p_total_tokens<0
       OR p_total_tokens<p_prompt_tokens+p_completion_tokens
       OR p_latency_ms<0 OR p_cost_usd<0
       OR lower(p_cost_usd::text) IN ('nan','infinity','-infinity')
       OR p_key_mode NOT IN ('platform','byo')
       OR (p_api_token_sha256 IS NOT NULL AND p_api_token_sha256!~'^[0-9a-f]{64}$')
       OR p_cached_input_tokens<0 OR p_cache_creation_input_tokens<0
       OR p_cache_read_input_tokens<0 OR p_billing_cache_creation_input_tokens<0
       OR COALESCE(p_cache_read_input_tokens,0)+COALESCE(p_billing_cache_creation_input_tokens,0)>p_prompt_tokens
       OR p_reasoning_output_tokens<0 OR p_reasoning_output_tokens>p_completion_tokens
       OR p_call_seq<1 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid gateway completion receipt'; END IF;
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
        key_mode,api_token_sha256,promotion_evidence_trusted,
        cache_read_input_tokens,reasoning_output_tokens,call_seq
    ) VALUES(
        event_id,p_company_id,p_thread_id,p_task_id,p_run_id,'openrouter',p_model,
        p_prompt_tokens,p_cached_input_tokens,
        COALESCE(p_cache_creation_input_tokens,p_billing_cache_creation_input_tokens),
        p_completion_tokens,p_total_tokens,p_cost_usd,p_latency_ms,
        p_key_mode,p_api_token_sha256,
        p_task_id IS NOT NULL AND p_cost_usd IS NOT NULL,
        p_cache_read_input_tokens,p_reasoning_output_tokens,p_call_seq
    );
    RETURN event_id;
END $$;

REVOKE ALL ON FUNCTION public.company_record_llm_gateway_event_with_cache(
    UUID,UUID,UUID,UUID,TEXT,INTEGER,INTEGER,INTEGER,INTEGER,INTEGER,NUMERIC,BIGINT,TEXT,TEXT,
    INTEGER,INTEGER,INTEGER,INTEGER
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_record_llm_gateway_event_with_cache(
    UUID,UUID,UUID,UUID,TEXT,INTEGER,INTEGER,INTEGER,INTEGER,INTEGER,NUMERIC,BIGINT,TEXT,TEXT,
    INTEGER,INTEGER,INTEGER,INTEGER
) TO hsm_company_executor;
