# Native Mac security control plane

The user requested policy sync, security telemetry and a dashboard while the
fixed Mac baseline is being completed. Package 0 acceptance remains mandatory;
this work does not enable native shell dispatch or grant network access.

1. Add closed native Mac desired-policy, sync-assessment and observation
   contracts. Preserve Linux v1. Scope configuration by company, workspace, host
   and revision; these references do not establish authenticated host identity.
   Uncompiled profile/proxy pins remain unknown. A reported acknowledgement is
   distinct from enforcement authority.
2. Persist immutable desired revisions with existing company policy admission,
   verified actor attribution, tenant RLS and governance provenance. Expose a
   bounded company snapshot of desired policy and real fixed-diagnostic server
   receipts. Keep host sync and collector status disconnected until authenticated
   native host/report transport exists. No operator-supplied observation can
   promote itself into trusted applied-policy evidence.
   The diagnostic view accepts only the four reserved server receipt kinds.
   Caller-appendable `dispatch_refused` records and inherited fork copies are
   excluded; a name prefix or actor label does not establish server provenance.
3. Show that snapshot in System health. Distinguish desired policy, unavailable
   acknowledgements, server-only observations and missing host telemetry. Link
   actual run receipts to the existing company run story. Reads and refreshes
   cannot activate a runtime. Company switching must clear the previous view.

Verification: closed-schema/public-core tests with mutation proofs, fresh and
upgrade database replay, tenant/append-only persistence checks, authenticated
public API refusals with receipts, Console parser/rendered tests and typecheck.
Use isolated candidates and private databases. Do not migrate the shared database
or activate operating runtime services from this task.

The server snapshot initially reports package 0 as pending unless that server
has loaded authoritative reviewed acceptance evidence. A successful diagnostic
receipt alone does not establish the six-role feasibility gate. Passing that
gate does not make policy sync, host telemetry or runtime integration connected.
