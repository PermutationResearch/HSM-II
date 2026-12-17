-- The MCP protocol version a given server speaks, per connector row.
--
-- The transport pins one offered version and refuses a server that negotiates
-- a different one — a deliberate guard, and the right default: you talk the
-- version you audited. But a registry whose whole purpose is "any MCP server"
-- meets servers pinned to older revisions; most published servers today still
-- answer `2024-11-05`. Loosening the shared negotiation check would weaken
-- every other lane that depends on it, so the version becomes a property of
-- the row instead: the operator states what their server speaks, and the
-- registry offers exactly that.
--
-- NULL keeps the runtime default.

ALTER TABLE public.company_mcp_connectors
    ADD COLUMN IF NOT EXISTS protocol_version TEXT;

ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_protocol_version_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_protocol_version_check
    CHECK (protocol_version IS NULL OR protocol_version ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');

COMMENT ON COLUMN public.company_mcp_connectors.protocol_version IS
    'MCP protocol revision this server speaks (e.g. 2024-11-05). NULL uses the runtime default.';
