# Task-aware tool-output compression pilot

This opt-in pilot selects exact lines relevant to the current task from large
tool results. It retains the original result and provides model-callable recall.
The first selector is deterministic and makes no additional provider requests;
the pilot does not download SWE-Pruner or Paritok models or claim their savings.

## Enable and rollback

Set `HSM_TASK_AWARE_TOOL_COMPRESSION=1` for the Company OS process. For Zeron's
native OpenRouter `hsm_acp` lane, set it in `COMPANY_OS_BROKER_ENV_FILE` (the
repository `.env` by default), alongside the native provider configuration.
Zeron deliberately clears inherited process environment; an ambient desktop
environment variable alone does not enable its pilot. The broker forwards this
flag only to the native ACP case. Any other value leaves the pilot disabled.
Restart the affected process to change an existing run's configuration. Unset
the variable and restart to restore the existing reducer. No schema migration, deployment,
runtime-policy activation, or automatic benchmark promotion is involved.

Company OS AgentChat uses its existing governed spill store and sealed
`require_read_receipts` observation policy. The pilot substitutes the task-aware
selector for the current deterministic diagnostic selector and registers
`recall_tool_output` in the same `ToolRegistry`. The current prompt and tool
arguments supply relevance hints; they cannot authorize tools or change source
evidence. The preview threshold remains `HSM_TOOL_SPILL_PREVIEW_BYTES` (12 KiB
by default), and the Company receipt quote limit remains eight lines.

Zeron's native `hsm_acp` lane installs the pilot only for the protocol-adapter
surface with the governed MCP catalog and a provider journal. It uses a 12 KiB
preview threshold and up to sixteen exact quote lines. The native lane stores
originals beside its exact provider journal path in a `.tool-results` directory.
On Unix, directories have mode 0700 and files have mode 0600. Publication is
atomic and immutable; reads reject symlinks and verify the stored locator and
content digest. The process needs write access to this directory, and operators
must retain it with the journal for later recall. It is session history, not a
disposable build artifact.

The implementation affects incoming results on these native provider loops.
It does not access Codex or Claude CLI private histories, compress their internal
file reads, or change Zeron's visible transcript into a different model context.

## Evidence and recall

The full original is persisted before exposing a compressed observation. The
transport independently verifies every proposed quotation against that original.
Persistence errors, reducer errors, unverifiable quotations, and candidates
larger than the bounded preview do not produce trusted compressed evidence.
Existing execution status and policy receipts remain authoritative.

Storage failure stops the turn with reconciliation required. Selector or
verification failure falls back to the existing reducer/preview. Detached
completions use the same verified path inside their untrusted-output envelope;
their artifact paths have a separate `landed` component so completion cannot
overwrite the earlier stub. No-progress detection hashes the original result,
not the changing locator or compression receipt.

The model uses the supplied locator and digest:

```json
{
  "locator": "hsm-spill://SESSION/TURN/CALL",
  "expected_digest": "sha256:SOURCE_DIGEST",
  "offset_bytes": 0,
  "max_bytes": 4096
}
```

`recall_tool_output` returns a bounded JSON page containing exact UTF-8 content,
the next byte offset and an end-of-output flag. Follow `next_offset_bytes` to
recover subsequent pages. The page cap is 4096 source bytes and 8192 serialized
bytes. Recall pages retain the ordinary tool policy and journal path and are
exempt from another compression pass.

With deferred discovery, first use `tool_search` to activate
`recall_tool_output`. Set its `expected_digest` argument to the receipt's
`source_digest` value. Native artifacts survive process restart, but restoring
an old session still requires the existing host-provided resume authority;
the standalone `hsm_acp` binary gains no new `session/load` authority.

Company OS resolves only an index record matching the admitted company, run,
session and locator. The model cannot select an object-store bucket or key.
The object size and digest are checked against the index, and shared recall
checks the expected source digest again. Recall therefore fails for another
session or run, changed/missing objects, mismatched digests, unavailable object
storage, artifacts outside the company's retention window, artifacts above the
16 MiB read limit, and explicit tool denial. Existing exact allowlists must include
`recall_tool_output` to expose it; the pilot does not override narrower policy.

## Verification and evaluation

Run the transport's offline evaluation and these integration checks:

```sh
bash scripts/cargo-reliable.sh run -p hsm-agent-transport --example task_aware_compression_eval
bash scripts/cargo-reliable.sh test --test company_tool_output_recall
bash scripts/cargo-reliable.sh test -p hsm-agent-cli --lib
bash scripts/agent-red-squigglies.sh
```

The checked-in offline report is
`docs/company-os/evidence/runs/task_aware_tool_compression_pilot_20261013.json`.

The Company public-seam tests exercise exact page recovery through the registry,
session/digest refusal, firewall denial and unbound store refusal. They do not
prove a live object-store deployment or cross-tenant PostgreSQL isolation; those
require a configured Company OS database and S3-compatible store.

Compare the pilot against the current reducer using identical source outputs,
task goals, quote limits and preview budgets. Record original and projected
bytes, verified quotations, target-evidence retention and original recall.
Byte reduction is not provider token reduction, a cost measurement, or evidence
of unchanged SWE-bench solve quality. Later live comparisons should also measure
task correctness, provider cache hit/miss tokens, latency and recovery reads.
Preserve raw results and the evaluation artifact; do not auto-enable the pilot
from a favorable offline score.

### Recorded pilot results (2026-10-13)

The seven curated offline fixtures retain 10/10 labeled task-evidence lines
under the task-aware selector versus 0/10 under the current reducer. Serialized
model-visible bytes fall from 11,037 to 5,284 (52.1%). These fixtures deliberately
exercise evidence in the middle of source output; this is a regression proxy,
not a representative solve-rate or provider-cost benchmark. Original recall and
digest verification passed for every fixture.

The final transport suite passed 51 unit tests and 53 public runtime tests.
Native ACP passed 31 library tests, including discovery, compression, recall
and journal correlation. Broker tests passed 3 cases, including opt-in forwarding
from protected local configuration.

The Company integration typecheck reached the root crate but was stopped by
the repository disk watchdog. The final warmed retry stopped with
`579832 KiB free is below 1572864 KiB` (exit 75), even after temporary build
cleanup. No compiler error was observed before termination.
It is not a passed check. The Company registry integration tests and live
PostgreSQL/S3 smoke were not run. Re-run those gates with sufficient disk space
before enabling the Company pilot in a deployment.

Scoped local hooks passed merge-conflict, case-conflict, large-file, JSON,
ShellCheck, gitleaks and rustfmt checks. YAML, TOML, Ruff and console Oxlint were
skipped because no matching files were supplied. The drift guard passed.
Shared-tree doctor reported zero fatal conditions and three warnings for
unrelated untracked migrations.

### Follow-up infrastructure checks (2026-10-13)

The isolated native PostgreSQL/S3 infrastructure gate passed all 498 current
migration checksums, TCP authentication and `hsm_company_runtime` role admission,
and an exact 32 KiB UTF-8 object roundtrip with SHA256 equality. The owned UUID
bucket was deleted and verified absent, both test services were stopped/joined,
and their data directories were removed. Evidence is in
`evidence/runs/task_aware_tool_compression_infrastructure_20261013.json`.

The first run exposed an empty-response parsing bug in the test runner's quiet
S3 cleanup; its failed report is retained separately. The minimal parsing fix
was verified by rerunning the same live gate. This gate exercises PostgreSQL
and real local SeaweedFS 4.48 S3 infrastructure; it does not execute the Company
spill-store/compression integration test or validate Fil.one credentials.
The user confirmed that remote credentials are not available.

The Company compression integration build remains queued behind the shared
integration compiler reservation. Run the S3-enabled public test and the full
isolated runner after that slot is released; see
`tests/company_tool_output_recall.md`. The runner also offers
`--infrastructure-only` for the narrower gate described above.

An eight-minute compiler reservation was subsequently released. The isolated
S3-enabled public-test build completed 266 dependency artifacts, then stopped
and joined at the reservation deadline (exit 143). No compiler errors were
reported, but no test executable was produced and the Company tests remain
unrun. The owned compiler process group was verified absent; partial artifacts
and a durable copy of the harness were preserved. The deadline receipt is
`evidence/runs/task_aware_tool_compression_build_20261013.json`.

The live comparison now requires the baseline to fail its observable
goal-evidence retention assertion before checking the reducer identity. The
runner accepts only that specific missing-evidence failure as the expected red
result. The corresponding baseline-red and pilot-green executions remain
pending the next compiler release.
