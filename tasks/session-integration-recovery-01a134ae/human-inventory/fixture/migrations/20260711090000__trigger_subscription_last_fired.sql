-- Daemon scheduler watermark: when a schedule-kind trigger subscription last
-- actually fired (distinct from last_delivered_at, which the poll/webhook
-- delivery lane owns). NULL means "never fired"; the scheduler then measures
-- due-ness from created_at so installing a daemon does not replay past
-- occurrences.
ALTER TABLE company_trigger_subscriptions
    ADD COLUMN IF NOT EXISTS last_fired_at TIMESTAMPTZ;
