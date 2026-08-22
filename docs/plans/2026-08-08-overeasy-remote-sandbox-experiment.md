# Overeasy Remote-Sandbox Experiment Implementation Plan

> **For Hermes:** Use subagent-driven-development skill to implement this plan task-by-task.

**Goal:** Build and, when credentials are available, run a 20-scenario Overeasy-on-Modal experiment that produces machine-readable evidence for crash recovery, branch isolation, deterministic replay, checkpoint receipts, credential isolation, and broker-only publication.

**Architecture:** Keep this as an eval-side adapter under `scripts/overeasy_experiment/`; do not wire it into `hsm-agent-core`, Company OS runtime dispatch, or the VCS broker. A standard-library contract module validates the scenario pack and evidence, while a Modal entrypoint owns the Linux/FUSE execution. Generated artifacts live under ignored `runs/overeasy/`; simulated results are explicitly non-promotable and can never satisfy the live gate.

**Tech Stack:** Python standard library for contracts/tests, Modal Python SDK for the optional remote runner, pinned Overeasy `v0.1.9` x86-64 Linux binary with SHA-256 verification, JSON/JSONL artifacts.

---

### Task 1: Freeze the 20-case experiment contract

**Objective:** Define exactly 20 scenarios spanning the six required properties and reject malformed or incomplete packs.

**Files:**
- Create: `scripts/overeasy_experiment/scenarios.json`
- Create: `scripts/overeasy_experiment/test_experiment.py`
- Create: `scripts/overeasy_experiment/experiment.py`

**Steps:**
1. Write failing tests asserting exactly 20 unique IDs, all six categories, bounded commands, and explicit expected evidence.
2. Run `python3 scripts/overeasy_experiment/test_experiment.py`; expect import/file failures.
3. Add the manifest and minimal validator.
4. Re-run the focused tests; expect pass.

### Task 2: Make evidence honest and promotion-safe

**Objective:** Ensure local simulation is useful for contract testing but cannot be reported as live Overeasy evidence.

**Files:**
- Modify: `scripts/overeasy_experiment/test_experiment.py`
- Modify: `scripts/overeasy_experiment/experiment.py`

**Steps:**
1. Write failing tests for required result fields, secret redaction, complete category coverage, and rejection of `execution_mode=simulation` by the live promotion gate.
2. Run the focused tests and confirm the expected failures.
3. Implement JSONL parsing, summary generation, redaction checks, and the live-only gate.
4. Re-run the focused tests; expect pass.

### Task 3: Add the pinned Modal/Overeasy runner

**Objective:** Provide a remote runner that installs the exact reviewed Overeasy binary, mounts only an immutable fixture lower directory, executes scenarios in isolated sessions, and returns evidence rather than publishing code.

**Files:**
- Create: `scripts/overeasy_experiment/modal_app.py`
- Modify: `scripts/overeasy_experiment/test_experiment.py`

**Steps:**
1. Write failing source-contract tests for the pinned release URL/checksum, FUSE package, named Modal secret, absence of production workspace mounts, checkpoint-before-termination, and no VCS publication command.
2. Run the tests and observe the expected missing-file failure.
3. Implement the minimal Modal entrypoint and remote sandbox lifecycle.
4. Re-run focused tests; expect pass.

### Task 4: Add operator documentation and one-command validation

**Objective:** Document credentials, isolation guarantees, artifacts, live invocation, and the exact adoption threshold.

**Files:**
- Create: `scripts/overeasy_experiment/README.md`
- Modify: `docs/EVAL_AND_META_HARNESS.md`

**Steps:**
1. Add a contract test requiring the README to distinguish `validate`, `simulate`, and `live`, and to state that simulation is not evidence.
2. Implement the documentation and eval-harness index entry.
3. Run `python3 scripts/overeasy_experiment/test_experiment.py`.

### Task 5: Verify locally and attempt the live gate

**Objective:** Produce a locally validated, runnable experiment and either a 20/20 live evidence pack or a precise prerequisite blocker.

**Steps:**
1. Run manifest validation and local simulation into a temporary directory.
2. Run the full focused unit suite.
3. Check only the presence—not values—of Modal/AWS/S2 credentials.
4. If present, run the documented Modal command and summarize the generated live JSONL.
5. Run `git diff --check`, `node scripts/shared-tree-doctor.mjs --attribute`, and `bash scripts/agent-red-squigglies.sh`.
6. Record exact outcomes in `tasks/todo.md`; never label simulation as a successful remote experiment.

## Adoption threshold

- Exactly 20 live results, all passing.
- At least one sandbox/host replacement proves checkpointed recovery.
- Independent sibling branches have different session IDs and cannot observe each other's mutations.
- Repeated branches from the same checkpoint produce identical declared hashes.
- Every accepted result binds session ID, checkpoint, immutable lower digest, result digest, scenario ID, and Overeasy release digest.
- No configured secret value occurs in workspace snapshots, stdout/stderr evidence, or generated artifacts.
- Remote workers have no writable production workspace, VCS broker socket, publication capability, or Company OS mutation credential.
- Any future product integration remains an adapter beside existing local CoW backends; it does not become a second task/memory/governance ledger.

## Risks and tradeoffs

- Overeasy is experimental, source-unavailable in the public repository, and currently unlicensed; this experiment can measure behavior but cannot clear procurement or source-audit risk.
- `S2` and `S3` add vendor, latency, and credential-management dependencies.
- The immutable lower-directory identity is load-bearing; a changed base invalidates a session even if its session ID still exists.
- A passing experiment supports an adapter proposal only. It is not sufficient evidence for production promotion.
