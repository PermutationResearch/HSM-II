# Overeasy remote-sandbox experiment

This is an eval-side, opt-in feasibility harness. It does not modify the HSM-II
runtime, Company OS data, the local workspace-clone ledger, or the VCS broker.
The remote worker can return only a content-addressed candidate receipt. It has
no production workspace mount, broker socket, publication capability, or
Company OS mutation credential.

Overeasy is experimental and its public repository currently exposes a binary,
examples, and documentation rather than licensed implementation source. This
harness therefore pins `v0.1.9` and verifies the published Linux binary SHA-256
before execution. A passing run is evidence for considering a separate remote
workspace-backing adapter; it is not authorization for production adoption.

## Validate

Validate the declarative 20-case pack without installing Modal:

```bash
python3 scripts/overeasy_experiment/experiment.py validate \
  --manifest scripts/overeasy_experiment/scenarios.json
```

## Simulate

Exercise manifest, JSONL, summary, and promotion-gate plumbing locally:

```bash
python3 scripts/overeasy_experiment/experiment.py simulate \
  --manifest scripts/overeasy_experiment/scenarios.json \
  --out-dir /tmp/hsm-overeasy-simulation
```

**Simulation is not evidence.** Every simulated row is marked
`execution_mode=simulation` and `verdict=not_evidence`; the live gate rejects it.

## FUSE probe

The live entrypoint first starts one Modal Sandbox with `vm_runtime`, mounts an
Overeasy session through `/dev/fuse`, checkpoints it, hashes the mounted tree,
and terminates it. The 20-case batch is not started unless that probe passes.

Create a least-privilege Modal secret named `hsm-overeasy-experiment` containing
only:

- `AWS_REGION`
- `AWS_ACCESS_KEY_ID`
- `AWS_SECRET_ACCESS_KEY`
- `OVEREASY_BLOB_BUCKET`
- `S2_ACCESS_TOKEN`

Use a dedicated empty bucket/S2 namespace. Do not place Company OS, VCS broker,
Git hosting, model-provider, or production credentials in this secret.

## Live 20-case run

Modal 1.5.3 requires Python 3.10–3.14. Install the pinned client with an
explicit supported interpreter in an isolated environment, authenticate Modal,
then:

```bash
python3.12 -m venv /tmp/hsm-overeasy-modal-venv
/tmp/hsm-overeasy-modal-venv/bin/pip install -r scripts/overeasy_experiment/requirements.txt
/tmp/hsm-overeasy-modal-venv/bin/modal run scripts/overeasy_experiment/modal_app.py \
  --manifest scripts/overeasy_experiment/scenarios.json \
  --out-dir runs/overeasy
```

Generated evidence is written below `runs/overeasy/live-*/`:

- `fuse_probe.json`
- `manifest.json`
- `results.jsonl`
- `summary.json`

The gate requires exactly 20 live passing rows, all declared assertions, the
pinned binary digest, zero detected credential values, and candidate-only
handoff with no publication attempt. Any missing or ambiguous evidence fails.

## Local verification

```bash
python3 scripts/overeasy_experiment/test_experiment.py
python3 -m py_compile \
  scripts/overeasy_experiment/experiment.py \
  scripts/overeasy_experiment/modal_app.py
```

The Modal/FUSE path cannot be exercised on macOS. It requires authenticated
Modal access and the dedicated storage secret above.
