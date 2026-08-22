# Awesome DSH Plugin: Company OS adaptation assessment

**Research date:** 2026-08-13  
**Decision:** Adapt the capability ideas selectively through existing Company OS contracts; do not install, embed, or mechanically port the catalog as a plugin pack.

## Scope and source pinning

The requested repository is an **awesome list**, not a distributable plugin collection. Its English README links to independently owned repositories and asks contributors to add one line to both language files. The catalog was inspected at commit [`b6d0400b93f967b7d9f41f0ad4f836eff6d1b4e9`](https://github.com/awesome-dsh-plugin/awesome-dsh-plugin/tree/b6d0400b93f967b7d9f41f0ad4f836eff6d1b4e9). The DSH host source was inspected at archive revision `47f9438`; the standalone community template was inspected at archive revision `68e1a7d`. Representative plugin manifests were read from their first-party repositories on 2026-08-13 and are linked below.

The catalog headline says **94 plugins**, but counting the linked rows under its seven plugin headings yields **95 entries**. This is a source inconsistency, not an inferred number:

After this snapshot was inspected, upstream commit [`6182f756ee34c0134b66f2ddb4793e2e2c741bd0`](https://github.com/awesome-dsh-plugin/awesome-dsh-plugin/commit/6182f756ee34c0134b66f2ddb4793e2e2c741bd0) landed with the message `fix(ci): commit zh page + sitemap; auto-sync README plugin counts`. The mismatch below is therefore a fact about the pinned `b6d0400` snapshot, not a claim that the current default branch still reports 94.

| Catalog category | Linked entries | Company OS adaptation lane |
| --- | ---: | --- |
| UI Enhancements | 20 | Company Console components, slots, and browser interaction; retain the Company OS API as state authority |
| Sessions & Messages | 10 | AgentChat/session projections, task/run lineage, memory, artifacts, and event ledgers |
| Tools & Capabilities | 20 | Native typed tools first; skills/scripts for procedures; MCP/connectors for authenticated or long-lived external services |
| Workflow & Automation | 10 | Native workflow frames, tasks, routines, scheduler/wakeup primitives, governance, and receipts |
| Notifications & Integrations | 7 | Connector accounts/sessions/triggers plus communication-effect approval and delivery evidence |
| Development & Runtime | 17 | Existing adapter/tool/extension registries; defer any new runtime or protocol until the runtime-consolidation gate permits it |
| Just for Fun | 11 | Optional Console experiments only; no operational-ledger role by default |
| **Counted total** | **95** | — |

Source: pinned [catalog README](https://github.com/awesome-dsh-plugin/awesome-dsh-plugin/blob/b6d0400b93f967b7d9f41f0ad4f836eff6d1b4e9/README.md). Its headline is 94, while its category rows count as 20 + 10 + 20 + 10 + 7 + 17 + 11 = 95. Treat the inventory as 95 catalog rows until upstream corrects or explains the mismatch.

## What a DSH plugin actually is

DeepSeek Harness describes itself as “everything is a plugin” and is built on Cordis. Its tutorial defines three plugin shapes: a named-export `apply(ctx)` function, an object with `apply`, or a `Service` subclass. A `cordis.yml` file composes modules, starts entries concurrently, and expresses ordering through injected service dependencies rather than list order. A thrown activation error is fatal, while a module-resolution error is logged. See the host's [first-plugin tutorial at the inspected revision](https://github.com/deepseek-ai/deepseek-harness/blob/47f9438/docs/cordis-tutorial/01-first-plugin.md) and [project README](https://github.com/deepseek-ai/deepseek-harness/blob/47f9438/README.md).

The distribution/install layer is more specific than the basic Cordis API:

- Plugins are Node ESM packages. The inspected host root requires Node `^22.19.0 || >=24.0.0` and pnpm 11.7.0. See the [host package manifest](https://github.com/deepseek-ai/deepseek-harness/blob/47f9438/package.json).
- A package becomes a profile layer by declaring `dsh.bundle.patch` in `package.json`; its `cordis.patch.yml` inserts or overrides composition rows. The CLI forwards package operations to pnpm, detects that declaration, and reconciles the profile's bundle list. See the host [`apps/cli/src/plugin.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/47f9438/apps/cli/src/plugin.ts).
- The template expects function plugins to export `name`, `inject`, `Config`, and `apply` as a namespace with no default export; service providers normally default-export a `Service` subclass. Configuration uses Schemastery. Listeners, timers, child processes, and registry entries must be scoped to the Cordis fiber and disposed. See the template [contracts](https://github.com/omdsh-dev/plugin-template/blob/68e1a7d/docs/dsh-plugin-contracts.md), [manifest](https://github.com/omdsh-dev/plugin-template/blob/68e1a7d/package.json), and [bundle patch](https://github.com/omdsh-dev/plugin-template/blob/68e1a7d/cordis.patch.yml).
- Web plugins can declare a `dsh.client` contribution and bind directly to DSH client packages and React. For example, [`dsh-custom-tool`](https://github.com/omdsh-dev/dsh-custom-tool/blob/main/package.json) declares web injection into DSH client runtime/settings/slot packages, while [`dsh-genui`](https://github.com/omdsh-dev/dsh-genui/blob/main/package.json) ships server, invariant, client, skill, and browser-asset surfaces.

Therefore “adapt all” cannot mean copying 95 uniform modules. The entries range from small deterministic tools to host/client replacements, session engines, external bridges, workflow runtimes, sandboxes, games, and desktop UI. Their only common denominator is targeting DSH/Cordis conventions.

## Maturity and provenance

The ecosystem observed here is extremely young. GitHub's first-party repository metadata showed that the catalog and DeepSeek Harness repositories were created on 2026-08-13. Representative catalog entries were also created or first pushed in early August 2026: the plugin template on August 11, `dsh-custom-tool` and `dsh-genui` on August 13, `dsh-turn-rewind` on August 13, and `dsh_workflow` on August 12. At inspection time, the DSH root called itself `0.1.0-rc.5`; representative plugins used versions such as `0.0.1`, `0.1.0`, `0.1.2`, and `0.8.0`, and several packages were `private: true`. Primary metadata: [DeepSeek Harness API](https://api.github.com/repos/deepseek-ai/deepseek-harness), [catalog API](https://api.github.com/repos/awesome-dsh-plugin/awesome-dsh-plugin), [template API](https://api.github.com/repos/omdsh-dev/plugin-template), [`dsh-custom-tool` API](https://api.github.com/repos/omdsh-dev/dsh-custom-tool), [`dsh-genui` API](https://api.github.com/repos/omdsh-dev/dsh-genui), [`dsh-turn-rewind` API](https://api.github.com/repos/Anionex/dsh-turn-rewind), and [`dsh_workflow` API](https://api.github.com/repos/icetomoyo/dsh_workflow).

The manifests also expose unstable dependency alignment: representative plugins depend on different Cordis names/versions (`cordis` versus `@deepseek-ai/cordis`, release candidates versus stable-looking ranges), different DSH release-candidate generations, TypeScript 5/6/7, pnpm or npm, and sometimes local `link:` development dependencies. Examples: [`dsh_workflow`](https://github.com/icetomoyo/dsh_workflow/blob/main/package.json), [`dsh-turn-rewind`](https://github.com/Anionex/dsh-turn-rewind/blob/main/package.json), [`dsh-tool-calculator`](https://github.com/omdsh-dev/dsh-tool-calculator/blob/main/package.json), and [`dsh-security-audit`](https://github.com/omdsh-dev/dsh-security-audit/blob/main/package.json). This is useful design material, but not evidence of a stable, mutually compatible production marketplace.

## Licensing

Licensing must be evaluated **per linked repository and per version**:

- DeepSeek Harness reports MIT and includes an MIT license. Source: [host API](https://api.github.com/repos/deepseek-ai/deepseek-harness) and [LICENSE](https://github.com/deepseek-ai/deepseek-harness/blob/47f9438/LICENSE).
- The catalog repository itself reports no detected license in GitHub metadata. Its README curates links; it does not grant a license over the linked implementations. Source: [catalog API](https://api.github.com/repos/awesome-dsh-plugin/awesome-dsh-plugin).
- Representative plugins vary: `dsh-custom-tool`, `dsh-genui`, `dsh_workflow`, `dsh-tool-calculator`, and `dsh-security-audit` declare MIT; the template, `dsh-turn-rewind`, and the Telegram bridge manifest declare BSD-3-Clause. Sources: their linked manifests above and the [Telegram manifest](https://github.com/LoserFox/telegram/blob/main/package.json).
- GitHub metadata for the Telegram repository showed no detected license even though its package manifest said BSD-3-Clause. That discrepancy is a reminder to confirm that a license text actually ships in the exact source/artifact before reuse. Source: [Telegram API](https://api.github.com/repos/LoserFox/telegram).

Conclusion: feature ideas may be independently reimplemented, but source reuse requires a provenance record, exact commit, license file review, notice/attribution handling, and dependency-license scan for each plugin. The awesome-list entry alone is insufficient authorization.

## Representative implementations and the useful idea to retain

| Representative | What it demonstrates | Company OS interpretation |
| --- | --- | --- |
| [`plugin-template`](https://github.com/omdsh-dev/plugin-template/tree/68e1a7d) | ESM/Cordis activation, schema, invariant companion, bundle patch, lifecycle tests | Useful checklist for activation/disposal tests, but translate into the universal extension manifest and native capability registries |
| [`dsh-custom-tool`](https://github.com/omdsh-dev/dsh-custom-tool) | User-authored sandboxed JavaScript tools plus Monaco UI and model-driven lifecycle | High-risk capability authoring; require Company OS trust, typed schemas, effect classification, quotas, approval, receipts, and a supported sandbox/runtime |
| [`dsh-genui`](https://github.com/omdsh-dev/dsh-genui) | Host prompt/skill + browser renderer + action loop | Map to bounded, schema-validated Console artifacts/actions; never allow generated UI to bypass host commands or tenant authority |
| [`dsh-turn-rewind`](https://github.com/Anionex/dsh-turn-rewind) | Persistent change ledger and workspace/session rewind | Reuse the product idea through Company OS event streams, task/run lineage, workspace leases, digests, and explicit recovery receipts |
| [`dsh_workflow`](https://github.com/icetomoyo/dsh_workflow) | Saved/resumable multi-agent workflows with QuickJS | Map semantics into native workflow frames/tasks/runs; do not add a second workflow ledger or QuickJS execution mode during the consolidation freeze |
| [`telegram`](https://github.com/LoserFox/telegram) | Long-poll bridge and per-chat sessions | Implement as a governed connector with account/session/trigger state, audience policy, idempotency, and delivery proof |
| [`dsh-tool-calculator`](https://github.com/omdsh-dev/dsh-tool-calculator) | Small deterministic registered tool | Best early-port shape: native pure tool with JSON schema, focused tests, and capability reference |
| [`dsh-security-audit`](https://github.com/omdsh-dev/dsh-security-audit) | Read-only, redacted local audit | Strong fit as a native read-only tool/skill with bounded outputs and evidence artifacts |

## Systemic incompatibilities with Company OS

1. **Runtime and composition mismatch.** DSH plugins execute inside a Node/Cordis service graph and mutate a pnpm-managed profile through YAML bundle patches. Company OS is a Rust/Postgres-centered product with explicit native tools, skills, connectors/MCP adapters, workflow frames, and a universal extension contract. There is no drop-in Cordis loader compatibility.

2. **Authority mismatch.** DSH's base contract is `apply(ctx, config)` plus injected host services. It does not by itself require a company, principal, task/run, server-minted resource-scoped token, or tenant rollout. Company OS requires extensions to be bound to company identity and policy. See [Universal extension contract](../company-os/UNIVERSAL_EXTENSION_CONTRACT.md).

3. **Ledger mismatch.** Session, workflow, task, memory, scheduling, and rewind plugins often own local state. Company OS makes Postgres the single operational truth and treats parallel ledgers as integration debt. See [world model and intelligence](../company-os/world-model-and-intelligence.md).

4. **Effects and governance mismatch.** A Cordis lifecycle disposer is good resource hygiene, but it is not Company OS authorization. Database, workspace, communication, financial, identity, external, and destructive effects need explicit effect classes, idempotency, approvals where required, prepare/commit/verify settlement, and receipts.

5. **UI mismatch.** DSH client plugins bind to its React runtime, slot packages, session types, and message rendering. Company Console can reuse interaction concepts, but components must be rewritten against Console surfaces and `/api/company/...`; browser code cannot become a second state authority.

6. **Dependency and release mismatch.** The sampled plugins target divergent, rapidly changing release-candidate host packages and package-manager/toolchain versions. Installing them together is not demonstrated by the catalog and could create peer-dependency and ABI/API conflicts.

7. **Security boundary mismatch.** Several entries add code execution, computer use, sandboxes, web bridges, database access, self-modification, or host patching. Company OS's extension contract forbids direct Postgres access and requires deny-by-default grants, trust/admission, quotas, resource isolation, telemetry, and kill switches.

8. **Program-policy mismatch.** The repository's runtime consolidation freeze disallows a new execution mode, provider protocol, language binding, alternate agent loop, or protocol server until the foundation gate is satisfied unless governed through the required dependency. A Cordis compatibility runtime, QuickJS host, or new sandbox backend is therefore not an incidental port.

## Recommended adaptation program

Use the catalog as a **capability backlog**, not an installation source:

1. Normalize the 95 rows into semantic capability records with upstream URL, pinned revision, category, proposed Company OS lane, effect class, data ownership, license status, overlap with existing features, and evidence needed.
2. Deduplicate before building. Many entries are atomic variants or overlapping presentations: the toolkit overlaps its individual tools; multiple notification plugins overlap; several navigation/share/sandbox/game entries occupy the same product lane.
3. Prefer existing primitives in this order: native tool → skill/script → Console feature → connector/MCP adapter → universal extension transport. Add a runtime only when those cannot express the capability and the consolidation gate authorizes it.
4. Pilot low-risk, high-value gaps first: deterministic pure tools, read-only audits/diagnostics, focused UI navigation, and notification delivery through existing connectors.
5. Treat workflow engines, arbitrary JavaScript tools, computer use, database agents, self-evolution, sandboxes, and rewind/workspace mutation as separate governed epics with adversarial tests and ledger design—not bulk ports.
6. For every promoted capability, bind it to `company_id`, semantic capability names, task `capability_refs`, typed input/output, effect class, resource scopes, trust/admission state, telemetry, and verification receipts.

## Bottom line

Yes, Company OS can cover the **ideas represented by all seven categories**, and it already has stronger primitives for many of them. No, the 95 linked implementations are not one compatible or licensable pack and should not be imported wholesale. The appropriate plan is an audited capability-by-capability translation into Company OS's native tool, skill, Console, connector, workflow, and universal-extension lanes, with source reuse allowed only after per-repository license and provenance review.

## Implemented Company OS port layer — 2026-08-13

The 20 rows that were genuine implementation candidates now have checked-in Company OS port contracts and executable targets. This does not mean all 20 are exact clones: the port registry deliberately records 4 as full native semantic matches and 16 as partial equivalents where Company OS ships a bounded preview or narrower safe behavior. Across the complete 95-row catalog, that produces 48 native equivalents, 40 partial equivalents, 7 governance-blocked entries, and no unowned candidates.

The implementation uses one native port registry rather than a Cordis compatibility runtime:

- `descriptive_statistics` is a Rust-native, read-only tool registered in the canonical tool registry. It computes bounded descriptive statistics, percentiles, frequency distributions, and Pearson correlation. The existing company tool seeding path projects it into each company's governed tool catalog.
- Nineteen Console/integration ports are described in `config/dsh-native-capability-ports.v1.json` and exposed through `/api/company/dsh-native-ports`. Marketplace renders their user-facing surfaces only when the corresponding company adoption lifecycle is `available`.
- Inline generative UI is declarative and allowlisted. It does not accept model-authored HTML, `srcDoc`, or scripts. File drop uses browser `File` handles and metadata without exposing host paths. Finance-like play remains a seeded virtual ticker with no orders or financial effect.
- The customizable status label integrates into AgentChat only after `dsh/ui-status-label` is promoted for that company. Other partial ports remain labeled as previews or shells where their upstream breadth or persistence semantics are not yet matched.

Availability remains governed separately from implementation. A port target may resolve only through the existing tool registry or the explicit checked-in native-port registry. It still must pass the company-scoped prepare, validate, and promote lifecycle, including tenant binding, requested/granted permission equality, effect classification, budget policy, provenance/license checks, validation digest, receipts, and WebAuthn for consequential effects. The seven blocked capabilities remain blocked.
