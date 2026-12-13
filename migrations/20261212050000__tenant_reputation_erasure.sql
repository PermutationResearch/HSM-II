-- A reputation query is immutable even when its task disappears. Let the
-- company cascade remove the event, without an intervening SET NULL update.
ALTER TABLE public.company_reputation_events
    DROP CONSTRAINT company_reputation_events_company_id_fkey,
    DROP CONSTRAINT company_reputation_events_task_id_fkey,
    ADD FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE,
    ADD FOREIGN KEY (task_id) REFERENCES public.tasks(id) ON DELETE NO ACTION;
