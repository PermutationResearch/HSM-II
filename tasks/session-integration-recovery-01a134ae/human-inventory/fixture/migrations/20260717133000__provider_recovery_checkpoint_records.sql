-- Private provider-recovery checkpoint kinds for Task 12C.
--
-- Provider operation IDs, idempotency keys, and accepted responses remain in
-- encrypted_record. Public metadata exposes only bounded kind/capability
-- facts, never request/response content or credentials.

ALTER TABLE company_tool_cycle_checkpoints
    DROP CONSTRAINT IF EXISTS company_tool_cycle_checkpoints_kind_chk;

ALTER TABLE company_tool_cycle_checkpoints
    ADD CONSTRAINT company_tool_cycle_checkpoints_kind_chk
    CHECK (record_kind IN (
        'user_turn',
        'assistant_tool_call',
        'tool_claim',
        'tool_result',
        'provider_request_start',
        'provider_dispatch_intent',
        'provider_accepted_response',
        'provider_resume_receipt',
        'provider_finish'
    ));
