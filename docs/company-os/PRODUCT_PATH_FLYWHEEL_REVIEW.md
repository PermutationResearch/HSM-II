# Company OS product path and flywheel review

Reviewed 2026-12-10 with the working tree at `68c5010aa`, including changes in
progress. The scope is the Company OS product path, the core runtime and all 16
families in the [plugin ring](../../config/company-os-plugin-ring.v1.json), plus
the separate Beads and training paths. The [capability map](CAPABILITY_MAP.md)
and its archived catalog describe a broader set of individual surfaces. This
review follows the active product and feedback paths by family. The
[desktop release inventory](supported-capabilities.json) is the source for
release support. A registered route establishes availability in a build.
A traced caller establishes how a workflow uses it. The findings and test
results below describe the reviewed snapshot. The follow-up section records
the later scoped changes and their separate tests.

## Product path

| Operator step                             | What the code connects                                                                                                                                                                                                                                                                                                                                                                                                                                                          | Gap relative to company ownership                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| ----------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Create a company and activate an operator | Workspace Start creates or selects a company and checks an active principal before dispatch. The separate Passport flow commissions company facts, policies, a starter roster, and first work. [Workspace Start](../../web/company-console/app/components/workspace/FirstRunOnboarding.tsx#L648) · [Passport](../../web/company-console/app/workspace/companies/new/page.tsx)                                                                                                   | No required step binds an authorized, versioned business ontology and the data approved for its use to the first proof.                                                                                                                                                                                                                                                                                                                                                 |
| Choose compute and a model                | Workspace Start accepts a worker snapshot reporting OpenRouter or Ollama. Models configures and tests inference providers. The local OpenAI-compatible adapter can serve inference through vLLM, llama-server, LM Studio, or a compatible endpoint. [First-run gate](../../web/company-console/app/lib/first-run-execution.ts#L14) · [Models](../../web/company-console/app/workspace/models/page.tsx) · [Local adapter](../../crates/hsm-agent-provider-http/src/local.rs#L13) | The first-run gate blocks providers outside its two supported lanes. When the backend health response is missing or unusable, the proxy can still report Ollama and allow task creation. The existing vLLM launcher and operator-surface contract has two failed assertions. The proof does not bind a model artifact digest, a company-controlled training job, or its data boundary. [Runtime snapshot](../../web/company-console/app/lib/agent-chat-runtime.ts#L238) |
| Model the business and operate            | The ledger tracks company work. Enterprise Context writes source snapshots, lineage, mappings, metrics, and access policy. Schema Catalog and Ask serve governed data discovery. Living World versions callable definitions, state, and evidence under review. [Enterprise Context](../../src/company_os/enterprise_context.rs#L147) · [Schema Catalog](../../src/company_os/schema_catalog.rs#L33) · [World](../../src/company_os/world_http.rs#L60)                           | The onboarding and training paths do not share an ontology revision. Advanced organization modeling is still classified as preview in the desktop inventory.                                                                                                                                                                                                                                                                                                            |
| Prove work on the ground                  | Workspace Start creates a governed task and dispatches through the AgentChat worker stream. Worker admission, context assembly, and terminal settlement record company work, with dedicated surfaces for approvals, receipts, and traces. [First proof](../../web/company-console/app/components/workspace/FirstRunOnboarding.tsx#L736) · [Worker](../../src/company_os/http_worker.rs#L8962) · [Settlement](../../src/company_os/task_terminal_settlement.rs#L330)             | The onboarding task carries the `first-run-proof-demo` label. It does not require an authorized field workflow, pinned ontology, or observed business outcome.                                                                                                                                                                                                                                                                                                          |
| Improve and release the model             | Review and Learn surface outcomes and corrections. Policy and skill promotion use candidate evidence and review. The separate training utilities export response examples and report dry-run statistics. [Learn](../../web/company-console/app/workspace/learn/page.tsx) · [Training export](../../scripts/meta-harness/company_os_training_export.py#L55) · [Dry run](../../scripts/meta-harness/company_os_training_dry_run.py#L40)                                           | No supported path links a reviewed dataset and ontology to a training run, weights or adapter, held-out evaluation, company approval, deployment, and rollback. The raw opt-in SFT capture writes local transcripts and has no such review step. The checked corpus manifest has 2 of 9 required gates satisfied and `ready: false`. [Capture](../../src/sft/mod.rs#L218) · [Corpus readiness](CORPUS_DATASET_READINESS.md)                                             |

## Capabilities used by the flywheel

The task/Beads selector ranks the ready frontier, records a choice, and can hand
off a claim to the normal admission contract. Outcome and decision evidence
feeds calibration. Self-improvement, decision curation, and World Repair each
have their own entry points, inputs, and gates. The repository briefing helper
reads `br`, `bv`, and Git. Its generated decision envelope can also read Company
OS recommendations and calibration. [Briefing helper](../../.claude/skills/flywheel-review/flywheel.py#L208) · [Decision envelope](../../scripts/generate-br-bv-decision-envelope.mjs#L163)

| Company OS capability                                                        | Connection found in the code                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| ---------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Core tasks, agents, limits, spend, admission, receipts                       | The selector uses the task frontier, declared skill references, agent capacity, retry and load signals, priority, age, and dependency pressure. Budget and autonomy constraints affect ranking or eligibility. Claims and dispatch use transactional authority and settlement. [Selector](../../src/company_os/flywheel_selector.rs#L358) · [Admission](../../src/company_os/admission_control.rs#L382) · [Settlement](../../src/company_os/task_terminal_settlement.rs#L330)                                                                                    |
| Core memory, context, tool policy, catalog                                   | A recorded selection attaches memory, coordination and skill-promotion evidence after ranking. Worker execution builds its own context and applies tool policy. This evidence projection does not provide a catalog-, memory-, or ontology-driven selector. [Selection](../../src/company_os/flywheel_selector.rs#L1232) · [Context projection](../../src/company_os/flywheel_context.rs#L519) · [Worker context](../../src/company_os/http_worker.rs#L3746)                                                                                                     |
| `flywheel`, `beads-bridge`                                                   | The feature routes expose selection, context, dynamics and calibration. Configured Beads projection and outbox lanes bind claims and outcomes to tasks and runs. Calibration and dynamics expose evidence. Near-tie canary is gated separately. [Routes](../../src/company_os/http_api/families.rs#L87) · [Launcher](../../scripts/company-os-up.sh#L1503) · [Run lineage](../../src/company_os/flywheel_outcome_lineage.rs)                                                                                                                                     |
| `external-adapters`, `execution-lanes`                                       | External and native execution can attach exact run lineage. Run forks can bind a selected branch to a flywheel gate. Adapter and execution-lane choices have their own controls. [External adapter](../../src/company_os/external_adapter.rs#L2159) · [Run-fork gate](../../src/company_os/run_fork/flywheel_gate.rs#L34)                                                                                                                                                                                                                                        |
| `self-improvement`, `decision-calibration`                                   | Automation can derive proposals from traces, replay eligible changes, open review, and measure or roll back applied changes. Decision curation yields an inert candidate. Explicit reuse and emerging runtime-policy evidence connect some qualified corrections to later decisions. AgentChat's normal skill router writes episode evidence directly. [Automation](../../src/company_os/http_ops.rs#L4121) · [Explicit reuse](../../src/company_os/decision_episodes_http.rs#L507) · [AgentChat routing](../../src/company_os/agent_chat_skill_routing.rs#L202) |
| `living-world`                                                               | With explicit enrollment and launcher opt-in, a retained world call failure can become a Beads repair, pass ordinary worker admission, and require reproduction evidence and human acceptance before closure. [Launcher](../../scripts/company-os-up.sh#L1581) · [World failure](../../src/company_os/world_http.rs#L1772) · [Repair verification](../../src/company_os/world_repairs/verification.rs#L245)                                                                                                                                                      |
| `desktop-control`, `openapi-connectors`, `email-control-plane`, `vcs-broker` | These families support task execution or act through their own governance paths. The selector does not evaluate their operation-level capability requirements. [Family composition](../../src/company_os/http_api/families.rs#L25) · [Selector skill parsing](../../src/company_os/flywheel_selector.rs#L324)                                                                                                                                                                                                                                                    |
| `passkeys`, `fleet-telemetry`, `review-intelligence`                         | These families supply authorization, telemetry, and review capabilities. No direct selector input or automatic adaptation from these family routes was identified. [Family composition](../../src/company_os/http_api/families.rs#L51) · [Review routes](../../src/company_os/http_api/families.rs#L162) · [Ranking](../../src/company_os/flywheel_selector.rs#L635)                                                                                                                                                                                             |
| `scenario-lab`, `radars`                                                     | These families can supply operational context, evidence, or opportunities for work through their own surfaces. They are not direct selector inputs. The selector operates on resulting eligible task rows. [Family composition](../../src/company_os/http_api/families.rs#L194) · [Task frontier](../../src/company_os/flywheel_selector.rs#L823)                                                                                                                                                                                                                |

### Findings that affect the feedback loop

1. **Guided Console claims lose selection lineage.** The Console records a
   decision, then asks Control v2 to claim the original task. Control v2 passes
   `selection_decision_id: None`. Calibrating a guided claim against its exact
   selection requires that identifier. If an approved near-tie canary selects
   a different task, the Console still prepares the original one. The shared
   claim path retains its normal admission checks. [Console handoff](../../web/company-console/app/components/workspace/FlywheelClaimHandoff.tsx#L65) · [Control v2](../../src/company_os/control_plane.rs#L835) · [Binding](../../src/company_os/claim_preparation.rs#L591)
2. **Optional skill references can hide eligible work.** The selector collects
   skill refs without using their role and rejects an explicit agent that lacks
   one of those skills. Canonical capability parsing treats optional, advisory,
   and related roles as non-required. [Selector parsing](../../src/company_os/flywheel_selector.rs#L324) · [Filter](../../src/company_os/flywheel_selector.rs#L381) · [Capability integrity](../../src/company_os/capability_integrity.rs#L58)
3. **Normal unattended dispatch has its own selection path.** The supervised
   scheduler orders eligible work by priority and update time, uses an assigned
   owner, and checks dependencies and claims. Recorded flywheel selections do
   not drive that scheduler. [Scheduler](../../src/company_os/http_ops.rs#L4960)
4. **Choice contracts do not close all adaptation loops.** Choice classes
   describe scoped controls for memory, skill, agent, model, tool, and run-fork
   choices. The allowance function is exposed through status. The reviewed
   execution paths have no general consumer that applies approved memory, skill,
   agent, model, or tool choices from that contract. [Choice classes](../../src/company_os/flywheel_selector/choice_classes.rs#L37) · [Allowance and status](../../migrations/20260729235900__flywheel_choice_class_gates.sql#L638)
5. **Reviewed decisions do not yet feed a company-owned model release.** The
   product needs a company-authorized dataset tied to an ontology revision, a
   reproducible training run, approval and activation of the exact resulting
   model artifact, and a measured outcome from work run on that version.
   [Decision learning contract](DECISION_LEARNING_CLAIM_CONTRACT.md) · [Training dry run](../../scripts/meta-harness/company_os_training_dry_run.py#L40)

The end-to-end proof for the product direction is one real company workflow on
company-controlled inference. Its task receipt identifies the model and ontology
versions, and its human-reviewed outcome links to a permitted dataset and the
next evaluated model artifact. Task, tool, data, and model release authorities
stay independently enforced throughout that workflow.

## Follow-up fixes and tested behavior

- The guided claim retains the exact selection ID and claims the selected
  task. A database-backed integration test verified that its settled outcome
  appears against that selection in calibration.
  [Guided claim test](../../src/company_os/control_plane/tests/guided_claim.rs)
- The selector uses canonical capability parsing so optional, advisory, and
  related skill references do not make work ineligible.
  [Selector tests](../../src/company_os/flywheel_selector/tests.rs)
- Four real Codex calls and isolated PostgreSQL verified the memory feedback
  path. A verified outcome moved the calibration count from 0 to 1 and put the
  evidenced v7 rule first in the next recommendation prompt. An authorized
  reopen returned HTTP 200, preserved the original terminal receipt, and
  brought the count back to 0. The following call restored the original
  baseline prompt. The launcher read the model from `.env`, and the Decision
  Episode kept the inference receipt and thread with `checkpoint: null`.
  [Codex lane](VENDOR_CLI_LANE.md) · [Verified memory use](../../src/company_os/decision_outcomes_http/memory_retrieval.rs)

## Verification boundary

The running local Console returned HTTP 200 for Start, Models, Learn, and World.
Backend health returned HTTP 200 with `probe_ok: true` and reported Ollama as the
worker's sole provider. The company inventory returned HTTP 401 without a
principal, so this probe did not exercise company-scoped selector or receipt
endpoints. No company task, model training job, or canary ran during the review.
The desktop release gate remains `blocked`, with 13 capabilities marked
`must-prove`.

Product-spine, plugin-ring, runtime-inventory, and Passport contracts passed
(51 tests). Console first-run and AgentChat runtime tests passed (18 tests).
World Repair, Beads publication, and curation tests passed (20 tests). The
synthetic training export and dry run passed (1 test). The vLLM serving contract
had 4 passes and 2 failures. Its launcher assertion expected a vLLM provider
default assignment, and its Console assertion expected a vLLM provider branch.
