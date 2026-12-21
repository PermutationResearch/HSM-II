-- Distinguish system-authored governance receipts from caller-posted events at
-- the storage layer, so provenance-sensitive consumers can trust only system
-- rows without maintaining a denylist of action names.
--
-- Fail-closed: trusted internal code inserts without naming `origin`, so it
-- defaults to 'system'; the caller-facing /governance endpoint always writes
-- 'external' and has no way to set 'system'. A caller can post any action name,
-- but the row can never be read back as a system-authored receipt.
ALTER TABLE governance_events
    ADD COLUMN origin TEXT NOT NULL DEFAULT 'system'
        CHECK (origin IN ('system', 'external'));

-- Backfill: any historical row already stamped `unverified` in its governance
-- provenance was caller-posted, not system-authored.
UPDATE governance_events
   SET origin = 'external'
 WHERE payload -> 'governance' -> 'identity' ->> 'actor_kind' = 'unverified';

CREATE INDEX idx_gov_company_action_origin
    ON governance_events (company_id, action, origin, created_at DESC);
