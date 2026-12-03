-- Add canonical_user_id to chat_threads so every thread is linked to the
-- stable internal person identity resolved at ingress.
-- NULL is allowed for threads created before this migration (legacy rows).

ALTER TABLE chat_threads
    ADD COLUMN IF NOT EXISTS canonical_user_id UUID
        REFERENCES user_identities(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_chat_threads_canonical_user
    ON chat_threads (company_id, canonical_user_id)
    WHERE canonical_user_id IS NOT NULL;
