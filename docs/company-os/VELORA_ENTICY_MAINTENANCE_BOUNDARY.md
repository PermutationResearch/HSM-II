# Enticy maintenance: ownership boundary and acceptance proof

This lane consolidates maintenance task, case, and approval authority in Company
OS. The adapter lives in the separately versioned MailOps application:
`velora_mailops/company_os_maintenance.py`. It composes the existing MailOps
engine in shadow mode with the existing Company OS HTTP APIs. It introduces no
Company OS route, migration, task store, or approval store.

## Ownership

| Record | Authority | MailOps role |
| --- | --- | --- |
| Original messages and mailbox state | Outlook | Consume provider delta pages |
| Company/property/unit binding | Approved company building records | Require an explicit binding and evidence reference |
| Maintenance task and verified closure | Company OS tasks | Use gateway conversation deduplication; never create a parallel Beads task |
| Maintenance case and next action | Company OS external records, `source_system=mailops` | Read current canonical state and publish versioned updates |
| Outbound proposal and human decision | Company OS gateway and approval service | Queue exact content; never decide or send |
| External delivery and repair completion | Provider receipts and reviewed completion artifacts | Preserve references; queued messages are not delivery evidence |
| Delta cursor, analysis cache, and sync health | Local MailOps processing state | Checkpoint only after canonical ingestion succeeds |

The local legacy case/dashboard tables remain advisory in this lane. Legacy
`graph-sync` and unconfigured `mail-sync` behavior remains available outside the
lane. This is an explicit adoption path, not a claim that all MailOps callers
already use canonical state.

## Maintenance sequence

1. Resolve the conversation against an operator-approved property/unit register.
   The adapter rejects missing units, cross-company bindings, and changed bindings.
   It does not certify that a referenced document's contents were reviewed.
2. POST the original message identity and conversation to `gateway/inbound`.
   Company OS owns conversation-to-task identity and duplicate delivery handling.
3. PUT the case into `external-records/case/<stable-ref>`. Company OS owns the
   record and immutable event history. Duplicate intake preserves workflow state.
4. Propose an acknowledgement through `gateway/outbox`; a person reviews the exact
   content in Company OS. Retrying unchanged content uses the same queue identity.
   Editing content or destination requires a separate server approval.
5. Propose the contractor follow-up through the same gateway, bound to the same
   task and the contractor conversation. Record actual delivery evidence and a
   timezone-qualified follow-up deadline separately.
6. Complete/verify the task through Company OS's existing closure gates. Only then
   can MailOps record completion evidence and a completed case projection.
   New messages on a completed case require operator review; duplicate historical
   messages do not reopen it.

A failed canonical write prevents the provider page checkpoint. On retry, task
creation is deduplicated by the gateway and case state is read from Company OS.
A lost response after a committed case write is recovered without a new case
version. Version conflicts stop processing for review instead of overwriting
another writer. Provider deletion does not delete the maintenance case.

## Explicit activation

No live mailbox, launchd job, connector policy, or customer record is changed by
the acceptance proof. Activation requires a connected Company OS email connector,
an authenticated company UUID, a company-scoped service token with the required
admissions, and approved bindings. Store live binding configuration outside both
repositories and never commit it or the token.

Example **synthetic** binding file:

```json
{
  "company_id": "00000000-0000-4000-8000-000000000001",
  "mailbox": "fixture@example.invalid",
  "connector_key": "fixture-outlook",
  "conversations": {
    "fixture-leak-thread": {
      "company_id": "00000000-0000-4000-8000-000000000001",
      "property_ref": "property:enticy-fixture",
      "unit_ref": "unit:fixture-4B",
      "evidence_ref": "fixture:approved-unit-register",
      "owner": "maintenance-coordinator"
    }
  }
}
```

Use the MailOps CLI with `COMPANY_OS_MAILOPS_TOKEN` supplied through the approved
secret mechanism:

```bash
python3 -m velora_mailops --company "$COMPANY_ID" --db "$MAILOPS_CACHE" \
  mail-sync --mailbox "$MAILBOX" --maintenance-bindings "$APPROVED_BINDINGS"

python3 -m velora_mailops --company "$COMPANY_ID" \
  maintenance-case --mailbox "$MAILBOX" --maintenance-bindings "$APPROVED_BINDINGS" \
  --case-ref "$CASE_REF" --action reply --text-file "$REVIEWED_DRAFT"
```

`--thread-id` selects the contractor conversation for a reply proposal.
`--action followup` requires `--evidence-ref` and `--due-at`.
`--action completion` requires `--evidence-ref` and a canonical terminal task.
These commands expose no approval-decision operation. Case operations use the
Company OS record; no local MailOps status is accepted as proof of closure.
Read the case's `external_ref` from the Company OS external-record list to obtain
`CASE_REF`; its payload retains the original conversation identity.

Binding lookup is intentionally exact and operator-driven for this first lane.
Unbound messages classified as actionable maintenance fail sync visibly instead
of being assigned to a guessed unit. Other topics remain shadow analysis and
are outside this proof's coverage.

## Proof and limits

Run `bash scripts/velora-enticy-maintenance-proof.sh`. Set `MAILOPS_PROOF_ROOT`
to an isolated MailOps checkout when developing the adapter.

The suite uses the real MailOps engine, SQLite cache, delta sync service, CLI,
maintenance adapter, and serialized HTTP client. Outlook and Company OS transport
are fixtures. Human decisions, external delivery, and task verification are
explicit fixture inputs, not simulated actions presented as live evidence.

Coverage includes the complete maintenance sequence; duplicate messages;
reconstructed service instances reading the persisted cursor; failed sync;
lost acknowledgement after commit; edited proposals after approval; repeated
approved queue requests; version conflicts; missing/wrong company bindings;
completion gates; and late messages on completed cases. The wire-contract
regression must fail against the old snake_case outbound client.

Run `bash scripts/company-os-gateway-postgres-e2e.sh` separately for the actual
Rust gateway/PostgreSQL proof. Fixture success does not establish deployed
connector permissions, real human approval enforcement, delivery, resident
identity accuracy, or repair quality. Production commissioning remains a distinct
gate requiring those observations.

## Verification recorded on 2026-10-08

- Installed-source offline proof: **36 tests passed**, including 15 maintenance
  acceptance tests and 21 existing sync/approval-settlement tests.
- Both existing gateway/outbound client self-checks passed after updating their
  fixture wire format. The maintenance lane does not use the local outbound
  execution callback; Company OS delivery workers own execution.
- Gateway wire-format and partial-sync exit-code regressions failed with their
  fixes removed, then passed with the fixes restored.
- `company-external-records-proof.sh` passed against a throwaway PostgreSQL
  cluster, including the full migration chain, replay, immutable events,
  tenant isolation, tombstones, and subsequent migrations.
- Ruff passed for the maintenance adapter, gateway client, and acceptance tests.
  CLI-wide Ruff failed with the same three findings as its original HEAD:
  unused `Candidate`, unused `VERIFICATION_CATEGORIES`, and an existing assigned
  lambda in client-name resolution. No lint configuration was changed.
- Python syntax, shell syntax, scoped diff whitespace, red-squigglies, and
  shared-tree doctor passed.
- Scoped hooks: merge conflicts, case conflicts, large files, JSON, ShellCheck,
  and gitleaks passed. YAML, TOML, Ruff, rustfmt, and console oxlint hooks were
  skipped because this root-repository file set did not match their inputs;
  the separate MailOps Ruff check is reported above.
- Pack validation through both launchers failed with exit 2 and no diagnostic
  output. JSON syntax passed; semantic pack validation is not claimed.
- The Rust gateway/PostgreSQL test did **not run**. Its first attempt failed
  because sandbox `shmget` was denied; the escalated retry started the isolated
  cluster but compilation was stopped by `cargo-reliable` with exit 75:
  `1528332 KiB free is below 1572864 KiB`. The test result is unverified, not passed.
- Legacy sync tests emitted existing ResourceWarnings for an HTTP error fixture
  and a SQLite connection. Tests still passed; these warnings are not suppressed.

Source was installed in the standalone checkout without committing, restarting
launchd, changing the integration pin, enabling a connector, or touching a live
customer database. Live commissioning is **not verified** by these results.
