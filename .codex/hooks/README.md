# Company OS governed tool hooks

For the complete harness, packaging boundaries, and the distinction between
instructions, warnings, and gates, see the [Codex harness guide](../README.md).

`company_os_governance_hook.py` is a thin pre/post adapter. It classifies tool
effects and sends bounded, redacted intent metadata to Company OS; it does not
compute authority. In enforce mode, only a ledger-backed Company OS response
can admit a mutation or cost-incurring action.

## Modes

- `audit` (default outside a governed Company OS task): run the existing trauma
  guard and report unavailable or incomplete governance as warnings.
- `enforce`: deny governed pre-tool calls when configuration, Company OS, the
  admission receipt, budget admission, required verifier receipt, or VCS broker
  lane is missing. A missing post-tool ledger receipt exits non-zero and stops
  the agent loop for repair.
- `off`: disable the Company OS adapter. The pre-hook still evaluates active
  trauma rules before returning.

Without an explicit mode, the hook selects `enforce` when any of these is
nonempty: `HSM_COMPANY_ID`, `HSM_TASK_ID`, `HSM_PRINCIPAL_TOKEN`,
`HSM_COMPANY_OS_RUN_GRANT`, `HSM_COMPANY_OS_RUN_GRANT_SIGNATURE`, or
`HSM_COMPANY_OS_RUN_ID`. Otherwise it selects `audit`. An invalid explicit
mode selects `enforce`. Merely installing the hook does not put ordinary
interactive sessions into enforced Company OS governance.

A supplied `HSM_COMPANY_OS_RUN_GRANT` selects the separate run-capability
pre/post path. The mode descriptions above describe the ordinary task-context
path; do not infer its audit or off behavior for a run-grant invocation.

In audit mode, the post-tool hook also attempts file leases for supported
structured edits. Conflicts warn after the edit and service failures allow
work to continue. The session-end hook attempts to release the session's
leases. See [dev-session file leases](../../docs/company-os/DEV_SESSION_FILE_LEASES.md).

The compaction hook is a reminder to reread applicable instructions. The
post-edit `agent-red-squigglies.sh` script is required by repository instructions
but is not automatically invoked by the current `.codex/hooks.json`.

Set these variables in the agent runtime, never in tracked files:

```text
HSM_COMPANY_OS_HOOK_MODE=enforce
HSM_CONSOLE_URL=http://127.0.0.1:3847
HSM_COMPANY_ID=<company UUID>
HSM_TASK_ID=<task UUID>
HSM_TASK_LEASE_ID=<active lease identity, when issued>
HSM_PRINCIPAL_TOKEN=<principal bearer>
HSM_COMPANY_API_BEARER_TOKEN=<transport bearer>
```

The default protocol endpoints are:

```text
POST /api/company/companies/{company_id}/agent-hooks/admission
POST /api/company/companies/{company_id}/agent-hooks/receipts
```

The context-continuity endpoints (operating rule "memory loss",
`docs/company-os/OPERATING_RULES.md`) are:

```text
POST /api/company/companies/{company_id}/agent-hooks/context-reset
POST /api/company/companies/{company_id}/agent-hooks/state-readback
```

`post_compact_reread.py` calls both on `SessionStart` for compact, resume, and
clear when the session holds a governed task. While a reported reset has no
readback after it, admission answers `reason:"state_readback_required"`; the
pre-hook then reads the state and denies the call with that state in the
reason.

They can be overridden with `HSM_COMPANY_OS_HOOK_ADMISSION_URL`,
`HSM_COMPANY_OS_HOOK_RECEIPT_URL`, `HSM_COMPANY_OS_HOOK_CONTEXT_RESET_URL`, and
`HSM_COMPANY_OS_HOOK_STATE_READBACK_URL` for a local authority adapter. The admission
response must include `allowed:true` and `admission_id`; cost-incurring calls
also require `budget.allowed:true`; VCS calls require
`execution_lane:"vcs_broker"`; high-stakes calls require a separate verifier
receipt. The receipt response must include `recorded:true` and `receipt_id`.
Failures must return `repair:true`; the second consecutive failure must also
carry a validated `hsm.company_os.escalation.v1` envelope with company scope,
streak/threshold evidence, an immutable governance-event pointer, and
`requested_authority:"advise"`. A failure must also return the company-scoped
`context_recovery_path`; the post-hook fetches that Postgres-backed overview
and injects a redacted, bounded repair context into the next agent step.

The hook sends input/result digests and a redacted, 2 KiB input summary. It does
not send raw tool results or put principal/transport bearers in JSON. Hook input
and response bodies are capped at 1 MiB. Trauma files use bounded regular-file
reads with `O_NOFOLLOW` where supported.

## Security boundary

This repository-local hook is defense in depth, not the root authority boundary:
an agent that can rewrite its own hook configuration can bypass it. Company OS
must still enforce principal, delegation, lease, budget, verifier, and mutation
legality transactionally in Postgres, and VCS authority must remain inside the
dedicated broker. Promotion should ratchet the hook/config digests and run the
focused test below.

```bash
python3 -m unittest discover -s .codex/hooks -p 'test_*.py'
```
