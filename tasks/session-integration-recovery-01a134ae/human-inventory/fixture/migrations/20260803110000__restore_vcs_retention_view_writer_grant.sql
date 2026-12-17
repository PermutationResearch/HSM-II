-- The VCS rewind SECURITY DEFINER procedures are owned by the sealed ledger
-- owner and append their completion receipt through the public retention
-- view.  The table-to-view substitution created a new ACL boundary, so retain
-- only the read/append rights required by INSERT ... RETURNING id.
GRANT SELECT, INSERT ON governance_events TO hsm_vcs_ledger_owner;
