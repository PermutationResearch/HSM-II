-- Decision history remains append-only for ordinary writes. Its two child
-- ledgers must follow the immutable episode root during authorized company
-- erasure; RESTRICT otherwise blocks every company that has decision events.
-- The existing company_decision_ledger_reject_mutation trigger already applies
-- company_erasure_cascade_permits, introduced by 20261013010200.
-- Task and goal references keep their existing RESTRICT behavior.
ALTER TABLE public.company_decision_episode_events
    DROP CONSTRAINT company_decision_episode_event_root_fk,
    ADD CONSTRAINT company_decision_episode_event_root_fk
        FOREIGN KEY (company_id, episode_id)
        REFERENCES public.company_decision_episodes(company_id, id) ON DELETE CASCADE;

ALTER TABLE public.company_decision_outcome_requests
    DROP CONSTRAINT company_decision_outcome_request_root_fk,
    ADD CONSTRAINT company_decision_outcome_request_root_fk
        FOREIGN KEY (company_id, episode_id)
        REFERENCES public.company_decision_episodes(company_id, id) ON DELETE CASCADE;
