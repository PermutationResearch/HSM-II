-- Explicit membership for confidential direct and named agent-mail channels.
CREATE TABLE agent_channel_members (
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    channel_id UUID NOT NULL,
    principal TEXT NOT NULL,
    added_by TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY(company_id,channel_id,principal),
    CONSTRAINT agent_channel_members_principal_chk CHECK (btrim(principal) <> ''),
    CONSTRAINT agent_channel_members_added_by_chk CHECK (btrim(added_by) <> ''),
    CONSTRAINT agent_channel_members_channel_fk FOREIGN KEY(company_id,channel_id)
        REFERENCES agent_channels(company_id,id) ON DELETE CASCADE
);
CREATE INDEX idx_agent_channel_members_principal
    ON agent_channel_members(company_id,principal,channel_id);

-- Preserve existing channel visibility deterministically.
INSERT INTO agent_channel_members(company_id,channel_id,principal,added_by)
SELECT company_id,id,created_by,'membership-migration' FROM agent_channels
WHERE kind='named'
ON CONFLICT DO NOTHING;

-- `direct_key` was historically encoded as two whitespace-delimited principal
-- slugs. Refuse ambiguous legacy rows rather than accidentally granting a
-- third principal access during backfill.
DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM agent_channels
        WHERE kind='direct'
          AND cardinality(regexp_split_to_array(btrim(direct_key), E'\\s+')) <> 2
    ) THEN
        RAISE EXCEPTION 'ambiguous legacy direct channel key requires reconciliation';
    END IF;
END $$;
INSERT INTO agent_channel_members(company_id,channel_id,principal,added_by)
SELECT company_id,id,member,'membership-migration'
FROM agent_channels, LATERAL regexp_split_to_table(direct_key, E'\\s+') member
WHERE kind='direct' AND btrim(member) <> ''
ON CONFLICT DO NOTHING;
