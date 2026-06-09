# RECURSIVE (HSM adaptation)

This repository uses a file-backed run protocol for long-horizon agent work.

## Required phases per run
1. requirements (`00-requirements.md`)
2. as-is (`01-as-is.md`)
3. to-be (`02-to-be.md`)
4. implementation summary (`03-implementation-summary.md`)
5. test summary (`04-test-summary.md`)
6. manual QA (`05-manual-qa.md`)

## Exit criteria
- No run may be marked complete without execution evidence (`execution_verified=true`).
- Tool traces, touched files, and run artifacts must be persisted.
- Manual QA checklist must be present for user-facing changes.
