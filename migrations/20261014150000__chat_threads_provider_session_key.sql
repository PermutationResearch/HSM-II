-- A companion thread can also be a provider chat session the desktop runs
-- through the provider broker (Claude Code, Codex, OMP, PI over ACP). Its key
-- is `acp-session:<session id the desktop sees>`; the broker's ACP recorder
-- writes each turn there so the conversation lives in Company OS rather than
-- only in the provider's own transcript (src/company_os/provider_conversation.rs).
-- Roster threads keep the exact `agent:<uuid>` form.
ALTER TABLE public.chat_threads
    DROP CONSTRAINT chat_threads_companion_key_chk,
    ADD CONSTRAINT chat_threads_companion_key_chk
        CHECK (
            companion_key IS NULL
            OR companion_key ~ '^agent:[0-9a-f-]{36}$'
            OR companion_key ~ '^acp-session:[^[:cntrl:]]{1,200}$'
        );

COMMENT ON COLUMN public.chat_threads.companion_key IS
    'agent:<company_agents.id> for a roster companion, or acp-session:<desktop session id> for a provider chat recorded by the broker; one thread per (company, companion_user_id, companion_key).';
