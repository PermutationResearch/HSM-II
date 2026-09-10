# Company OS Diagnostic V1

`hsm.company_os.diagnostic.v1` is the cross-tool read model for analyzer findings. It does not replace a language server, compiler, test runner, security scanner, or policy checker. Those producers remain authoritative for the finding. Company OS owns correlation, lifecycle, evidence links, presentation, and follow-up work.

The machine-readable schema is [`schemas/company_os_diagnostic.v1.json`](../../schemas/company_os_diagnostic.v1.json).

## Persistence model

Three tenant-isolated stores preserve the authority boundary:

- `company_diagnostic_runs` is an append-only record of a complete analyzer snapshot. It is keyed by company, producer, package, workspace, source revision, source digest, and idempotency key.
- `company_diagnostic_findings` is the append-only normalized projection of exactly what an analyzer reported. Every source span carries its own content digest.
- `company_diagnostic_annotations` is an append-only ledger for agent explanations and proposed patches. Its authority is always `inferred`.
- `company_diagnostic_issues` is a mutable, disposable inbox projection. It can be rebuilt from the immutable snapshots.

Raw analyzer output is retained by the evidence system and referenced through `raw_output_ref`; it is not copied into the diagnostic row. Command receipts use `receipt_ref`.

## Producer interface

Submit one complete snapshot with:

```http
POST /api/company/companies/{company_id}/diagnostics
```

```json
{
  "snapshot_status": "complete",
  "idempotency_key": "ty:2026-09-10T01:00:00Z:repo-digest",
  "producer": { "name": "ty", "version": "0.0.1-alpha.20" },
  "package": "scripts",
  "workspace_ref": "company-os",
  "source_revision": "git:0123456789abcdef",
  "source_digest": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "task_id": null,
  "agent_run_id": null,
  "receipt_ref": "receipt:command:123",
  "raw_output_ref": "evidence:analyzer-output:123",
  "findings": [
    {
      "rule_id": "unresolved-attribute",
      "producer_fingerprint": "9172a75dfee76256",
      "severity": "error",
      "message": "Attribute `add` is not defined on every member of the inferred union",
      "primary_span": {
        "path": "scripts/ai_corpus_semantic_index.py",
        "digest": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "start": { "line": 766, "column": 17 },
        "end": { "line": 766, "column": 20 }
      },
      "related_spans": [],
      "help": [],
      "code_frame": {
        "start_line": 765,
        "lines": ["for token in tokens:", "    buckets[key].add(token)"]
      },
      "root_cause": {
        "key": "mixed-container-types",
        "label": "Mixed container types"
      }
    }
  ]
}
```

An empty `findings` array is a successful clean run. It closes every previously open issue in the same producer/package/workspace scope. A producer must never submit partial output as a complete snapshot: failed and interrupted analyzers cannot prove that an absent diagnostic is fixed.

Snapshots in one scope must arrive in strictly increasing `observed_at` order. Stale or reordered results are rejected so a slow older run cannot reopen or close issues after a newer run has already settled the inbox.

Company OS computes its own fingerprint from the producer, rule, source location, root-cause key, and optional producer fingerprint. The optional producer value disambiguates multiple findings from one rule at the same location, but it is never accepted as a global identity by itself.

### Adapter mapping

`ty check --output-format gitlab` maps directly:

| ty GitLab field | Diagnostic V1 field |
| --- | --- |
| `check_name` | `rule_id` |
| `fingerprint` | `producer_fingerprint` discriminator |
| `description` | `message` |
| `severity` | normalized `severity` |
| `location.path` | `primary_span.path` |
| `location.positions.begin/end` | `primary_span.start/end` |

Cargo adapters consume `cargo --message-format=json-render-diagnostics`. Test and security adapters follow the same input interface and retain their native output as evidence.

The performance gate consumes `bench-compare.json` as producer `benchmark`.
Each failed metric becomes a `performance-regression` diagnostic anchored to
the revision-bound workload source. A passing complete comparison produces an
empty snapshot, so the lifecycle changes to `fixed` only after the benchmark
analyzer itself stops reporting the failure. CI uploads the ingestible
`company-os-diagnostics.json` beside the raw benchmark artifacts.

The repository adapter can normalize either format into an ingestion payload:

```bash
node scripts/company-os-diagnostics.mjs \
  --producer ty \
  --report path/to/ty.gitlab.json \
  --source-root . \
  --workspace-ref company-os \
  --source-revision git:0123456789abcdef \
  --source-digest sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \
  --raw-output-ref evidence:analyzer-output:123 \
  --idempotency-key ty:run-123
```

`source-digest` is the digest of the runner's complete analyzed-file manifest, including clean files. The adapter refuses to derive it only from files that happened to contain errors, because that would make a clean rerun impossible to verify.

## Lifecycle rules

Lifecycle is derived only after a complete snapshot commits:

- `new`: the fingerprint has never appeared in this scope.
- `recurring`: it was open and appeared again.
- `fixed`: it was open and is absent from the newest complete snapshot.
- `regressed`: it was previously fixed and appears again.

This makes analyzer disappearance, rather than an agent claim or code edit, the proof of repair.

## Agent annotations

Agents add explanations or patch proposals through:

```http
POST /api/company/companies/{company_id}/diagnostics/{diagnostic_id}/annotations
```

```json
{
  "authority": "inferred",
  "text": "This name is initialized as both a set and a list on different control-flow paths.",
  "proposed_patch_ref": "patch:456",
  "evidence_refs": ["trace:agent-analysis:789"]
}
```

The API rejects any authority other than `inferred`. Adding an annotation never modifies the analyzer finding.

## Console

The `/workspace/diagnostics` view lists `path:line:column`, renders revision-bound code frames, groups root causes, and filters by producer, rule, severity, package, task, and lifecycle state. It links to the source revision, run, task, command receipt, raw analyzer evidence, and patch proposal when those references exist.
