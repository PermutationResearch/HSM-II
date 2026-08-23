# Private corpus improvement program status

Status as of 2026-08-23. “Complete” below means the current safe deliverable is
implemented and verified; it does not erase the listed future gate.

| Area | Current evidence | Status | Future gate |
| --- | --- | --- | --- |
| Local searchable history | Durable mode-0600 SQLite index; 4,259 conversations / 458,282 documents; governed MCP search returns hashed bounded evidence; retained provider JSONL contains 4,270 current conversations / 423,598 events | Complete | Re-normalize again when a fresh point-in-time snapshot is required |
| Reusable skills | Two reviewed portable skills installed and discovered by HSM-II strict catalog; two realistic forward cases passed; two canonical tenant rows and system receipts independently re-read | Complete at repo and tenant layers | Require a new immutable version, fresh forward evidence, and a new receipt for future content changes |
| Realistic evals | Six synthetic secret-free failure-mode cases ran through Company OS/Ox Alpha and passed manual audit 6/6 | Complete initial pack | Expand with task-matched held-out cases as reviewed labels grow |
| Agent-quality analysis | Private aggregate report plus secret-free baseline covering source, tool, repeated-call, duration, and six quality-signal classes | Complete initial baseline | Add cost/context/causality only when the source telemetry supports it |
| Fine-tuning/preference data | Machine readiness gate validates `ready=false`, 2/9 required gates passing, and no export/upload | Correctly withheld | Pass every rights, dedup, label, preference, fidelity, and contamination gate |
| Project history/documentation | Promotion review, corpus operations, five operator runbooks, quality baseline, readiness guide, and durable task trail | Complete current documentation | Continue normal updates when behavior changes |
| Personal coding analytics | Aggregate source/tool/session/failure trends are available without private text | Complete within redaction boundary | Project-attention and cost analytics need separately retained, privacy-reviewed metadata |

## Important boundaries

- The normalized JSONL files are retained privately and verified. They are a
  newer snapshot than the existing search index, which has 11 fewer conversations.
- Corpus evidence is untrusted and has no instruction authority.
- Portable repo skills are live for Company OS discovery. The authenticated
  tenant has exactly two promoted `company_skills` rows, each backed by a
  system-origin `company_skill_upserted` receipt under `company_os:tools`.
- Failure-pattern counts are lexical review candidates, not proof of agent
  fault or recovery quality.
- No fine-tuning, preference optimization, dataset export, or remote upload was
  performed.
