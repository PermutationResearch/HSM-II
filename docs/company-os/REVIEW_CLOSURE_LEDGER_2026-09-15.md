# Review closure ledger, 2026-09-15

Closure state for findings F-001 through F-009 of the 2026-09-15 project
review, alongside Codex's coordinator synthesis in
[PLATFORM_GRADE_REVIEW_2026-09-15.md](PLATFORM_GRADE_REVIEW_2026-09-15.md).
Every row says what was executed on this host today, what was decided as a
reversible default, and what still blocks. "Executed" means a dated artifact
exists in this tree; "decided" means an ADR the founder can reverse; "open"
means neither. Nothing here is release authority.

Host constraints that shaped the day: no cargo test link is possible (needs
24 GiB free, host had 4 to 6 GiB), the Company OS API was not running, and the
operating cluster has `archive_mode=off`.

| Finding | State | Executed today | Decided today | Still blocking |
|---|---|---|---|---|
| F-001 clean, attested candidate | open, narrowed | Producer signing key generated inside the founder's credential boundary and enrolled for all nine gates in `config/company-os-maturity-signers.v1.json`; verifier and its 20 tests accept the registry | [ADR 0002](../adr/0002-release-subject-attended-console-alpha.md): the subject is the attended browser-Console Alpha | one clean tree (495 dirty entries across sessions), an independent verifier principal, nine evidence bundles |
| F-002 tenant isolation | executed at the database layer | Inventory of 434 scoped tables (172 enforced, 259 structural-only) bound to head `20260914040000`; adversarial probe: 0 leaks under absent or forged context for every serving lane, signed context equals baseline; evidence in `evidence/tenant-isolation/` | none needed | HTTP-layer proof on the 259 structural-only tables (110 readable by the runtime lane without context); caches, logs, prompts |
| F-003 crash and recovery | partially closed 2026-09-17 | PITR drill **passed** on the operating cluster (14/14 checks, 7.3 GB base backup verified, recovery to a second-precise target, verified read-only in 9 s): `docs/company-os/evidence/pitr-drill-2026-09-17/`, tooling `scripts/company-os-postgres-wal-archiving.sh` + `scripts/company-os-postgres-pitr-drill.sh`. The archive is a local directory, not off-host storage, and write cutover was not exercised | `bash scripts/company-os-postgres-pitr-drill.sh` | off-host archive target and a second-host drill; the Rust concurrency and crash suites still need the test link |
| F-004 customer baseline | closed by narrowing | none | [ADR 0002](../adr/0002-release-subject-attended-console-alpha.md): GPUiX desktop and hosted serving are preview; the 13 `must-port` rows stay open for their own gate | reversing the ADR reopens this in full |
| F-005 customer value | decided, not measured | none | Frozen thresholds and a 2026-10-31 review date in `WORKFLOW_VALUE_MILESTONE.md` | the ten cases through three arms; zero result records exist |
| F-006 SLOs, paging, owners | decided, not instrumented | `config/company-os-service-objectives.v1.json` and `OPERATIONAL_OWNERS.md`, contract-tested | [ADR 0003](../adr/0003-service-objectives-and-operational-owners.md): numeric targets, burn policy, named primary for every role | every backup and the independent verifier are unassigned; SLIs are not aggregated, dashboarded, or paged |
| F-007 performance and cost | partly executed | Cost model (Codex); finite gateway ceilings in installer, Compose, dev script, and source, with the measured gap (139 companies, 0 policy rows, empty env) | none | the gateway unit tests (need the test link); a load run (API was down); 1x/10x/100x mixed load |
| F-008 onboarding | closed for the Alpha subject | README keeps one install path and links the three quickstart profile jobs; legacy runtime quarantined; first-run actions gated on the verified provider; all contract-tested | none | docs-site parity is not contract-tested |
| F-009 security fragmentation | executed and gated | Threat model (Codex); `cargo audit` 34 advisories and `npm audit` 5 (one critical in Next.js) recorded in `evidence/supply-chain/`; every finding carries an owned exception expiring 2026-10-15; `scripts/company-os-supply-chain-gate.mjs` fails on expiry and runs in a SHA-pinned workflow | 30-day exception policy | the dependency bumps themselves (need a build); TLS enforcement for hosted; per-tenant key custody |

## How to reproduce today's executed evidence

```bash
node scripts/company-os-tenant-isolation-inventory.mjs --database-url "$HSM_COMPANY_OS_DATABASE_URL" --check
node scripts/company-os-tenant-isolation-probe.mjs --database-url "$HSM_COMPANY_OS_DATABASE_URL"
node scripts/company-os-supply-chain-gate.mjs --cargo-audit <(cargo audit --json) --npm-audit <(npm --prefix web/company-console audit --omit=dev --json)
node --test scripts/company-os-tenant-isolation-inventory.test.mjs scripts/company-os-tenant-isolation-probe.test.mjs scripts/company-os-supply-chain-gate.test.mjs scripts/company-os-service-objectives.test.mjs scripts/company-os-onboarding-docs.test.mjs
```

## Decisions the founder can reverse

ADR 0002 (release subject), ADR 0003 (service objectives and owners), the
frozen value thresholds, and the 30-day exception policy. Each is marked
"adopted default" in its file.

## Authority and agent-governance review (run later on 2026-09-15)

The combined review in
[AUTHORITY_AND_AGENT_GOVERNANCE_REVIEW_2026-09-15.md](AUTHORITY_AND_AGENT_GOVERNANCE_REVIEW_2026-09-15.md)
returned **REVISE** and adds six CRITICAL findings (AG-1 to AG-6) that sit
above the platform review's F-list: absent autonomy policy admits unattended
work with no limits on all 139 companies, spend is priced at $0 by default,
agent identity carries human authority, tool authority is unsealed with the host
bearer reachable from in-process tools, Remote MCP strict mode is a
model-settable boolean, and external sends in the extension lane allow by
default. AG-1, AG-2, AG-4, and AG-7 block unattended agents even for the Alpha
subject.
