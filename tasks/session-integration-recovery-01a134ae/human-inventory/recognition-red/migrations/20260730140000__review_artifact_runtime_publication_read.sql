-- The authenticated review-artifact read model independently rejoins its
-- immutable artifact to the completed broker publication. The artifact table
-- grant alone is insufficient for that join under the runtime/read-only lanes.
-- Publication rows contain bounded provenance, not the workspace capability
-- bearer; mutation remains broker/ledger-owner only.

GRANT SELECT ON company_vcs_broker_publications
TO hsm_company_runtime, hsm_company_readonly;
