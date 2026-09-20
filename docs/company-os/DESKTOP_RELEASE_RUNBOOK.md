# Company OS Desktop release candidate runbook

This runbook records evidence for one already-frozen macOS arm64 candidate. It does not build, sign, publish, or silently skip a phase.

## Clean-machine runner

Use a dedicated clean macOS arm64 account or machine. Put one executable hook for each lifecycle phase in a private hooks directory:

1. `clean_install`
2. `launch`
3. `guided_first_run`
4. `proof_receipt`
5. `restart`
6. `provider_failure`
7. `provider_recovery`
8. `upgrade`
9. `rollback`
10. `uninstall`
11. `purge_uninstall`

Each hook receives the immutable candidate path as its only argument and the candidate ID, SHA-256, and phase in `HSM_DESKTOP_CANDIDATE_ID`, `HSM_DESKTOP_CANDIDATE_SHA256`, and `HSM_DESKTOP_LIFECYCLE_PHASE`. Hooks may print progress, then must print one final JSON object. The proof and provider-recovery hooks must return `receiptId`; provider failure must return `failureObserved: true`; upgrade and rollback must return the observed `version`.

Run:

```bash
bash scripts/company-os-desktop-lifecycle-smoke.sh \
  --candidate /path/to/frozen/Company-OS.dmg \
  --candidate-id company-os-desktop-VERSION-macos-arm64-rc1 \
  --hooks-dir /private/path/to/clean-machine-hooks \
  --evidence runs/company-os-desktop-release/CANDIDATE_ID/lifecycle.json
```

The harness re-hashes the candidate before every phase and afterward, rejects missing, non-executable, skipped, or failed hooks, redacts credential-shaped output, and writes mode-0600 evidence even when the run fails. A failed or incomplete lifecycle is a release stop.
