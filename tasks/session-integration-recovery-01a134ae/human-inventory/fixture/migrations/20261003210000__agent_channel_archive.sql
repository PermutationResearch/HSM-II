-- Soft archive for named agent channels (Zeron desktop "groups").
--
-- An archived channel keeps its rows, members, messages, and membership
-- history; it is hidden from the default channel listing and refuses new
-- messages and group turns. `archived_at IS NULL` means active.
--
-- Projection safety: no trigger, view, or event stream snapshots the whole
-- `agent_channels` row. The membership event stream
-- (20260810173000__agent_channel_membership_event_sourcing.sql) builds its
-- snapshot from `agent_channel_members` columns only, and its triggers on
-- `agent_channels` fire on INSERT and DELETE, not UPDATE. Adding a column
-- therefore cannot drift a replayed snapshot.
--
-- Grants: `hsm_company_runtime` already holds table-level
-- SELECT, INSERT, UPDATE, DELETE on `agent_channels`
-- (20260728010000__company_ledger_roles_and_terminal_receipts.sql), which
-- covers a new column. No grant is added.

ALTER TABLE public.agent_channels
    ADD COLUMN IF NOT EXISTS archived_at TIMESTAMPTZ NULL;

COMMENT ON COLUMN public.agent_channels.archived_at IS
    'Soft archive time for a named channel; NULL means active. Archived channels refuse new messages.';
