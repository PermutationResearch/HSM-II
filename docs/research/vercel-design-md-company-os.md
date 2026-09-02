# Vercel `design.md`: a Company OS adaptation

<!-- PREFLIGHT 2026-08-31: Goal: document Vercel's first-party design.md mechanism and the evidence needed to judge a Company OS adaptation. Risk 1: article blocked -> inspect first-party page data and linked repositories. Risk 2: linked material is secondary -> exclude it. Risk 3: inference is confused with upstream fact -> label Company OS synthesis separately. Abort if article and page data are inaccessible. -->

**Finding:** yes. The pattern is a strong fit for Company OS if it becomes a governed, versioned company capability rather than a large prompt that silently rewrites itself. Company OS already has most of the control plane: `company_skills`, task capability references, fixed eval packs, traces, verifier-gated promotion, and human approval.

## What Vercel actually built

Vercel distinguishes two scopes:

- In its own repositories, a routed `product-design` skill sits beside components, source, exemplars, lint rules, and eval fixtures. Repository instructions tell agents when to load it ([Vercel, “Teaching agents product design,” June 25, 2026](https://vercel.com/blog/teaching-agents-product-design-at-vercel#inside-the-product-design-skill)).
- For reports, proposals, and one-off pages made outside those repositories, a public [`design.md`](https://vercel.com/design.md) supplies portable judgment and a public [`vercel-brand.css`](https://vercel.com/geist/vercel-brand.css) supplies the mechanics ([Vercel, “How our agents build on-brand pages,” August 31, 2026](https://vercel.com/blog/how-our-agents-build-on-brand-pages-with-design-md#the-three-parts-that-make-the-system-work)).

The portable system has three layers:

| Layer | Responsibility |
|---|---|
| `design.md` | Frame the reader's job, preserve claims and caveats, choose information architecture and composition, document the CSS API, name unwanted generated-design patterns, and require inspection. |
| Published CSS | Constrain typography, spacing, themes, controls, tables, charts, and report primitives. The agent uses documented classes; the browser loads the CSS, so the stylesheet implementation does not consume model context. |
| Eval and feedback loop | Run frozen scenarios, route corrections to prose/CSS/code/harness, compare versions blindly, and keep final changes human-reviewed. |

This is not “put the brand book in a prompt.” Vercel reports that its first attempt—collapsing the repository skill into one public prompt—produced inconsistent interpretations because prose lacked the surrounding components and shipped examples. It rebuilt the file from fixed scenarios and observable corrections ([approach](https://vercel.com/blog/how-our-agents-build-on-brand-pages-with-design-md#how-we-approached-building-designmd)).

## File format and agent workflow

The live file is ordinary Markdown with Agent-Skill-style YAML front matter (`name`, `description`). Its conventions are more important than its filename:

1. State scope, brand/product context, and a conflict priority order.
2. Preserve the caller's framework and facts; ask only when an unknown could change material meaning.
3. Work in passes: frame the reader's job, choose a composition, apply the authoritative visual system, then render/inspect/revise.
4. Separate executive and audit reading paths; keep claims, units, formulas, qualifiers, privacy constraints, sources, and caveats intact.
5. Publish an explicit bounded API of allowed classes and tokens, plus exact shell/asset rules. Page-specific extensions use a separate namespace rather than overriding foundation primitives.
6. Encode accessibility, responsiveness, light/dark behavior, network/dependency limits, and a named rejection list for common generated-design reflexes.

The upstream [`design.md`](https://vercel.com/design.md) is the normative example. Its front matter has no version identifier, so reproducible runs must record the fetched content hash or snapshot, not just the mutable URL.

Do not rely on discoverability alone. Vercel's earlier article says agents failed to invoke an available skill in 56% of separate Next.js eval cases; Vercel therefore uses persistent repository instructions to trigger the skill and tests retrieval separately from rule application ([explicit trigger guidance](https://vercel.com/blog/teaching-agents-product-design-at-vercel#2-add-an-explicit-trigger-and-firm-boundaries)).

Vercel's improvement workflow freezes prompt, mock inputs, model/configuration, viewport, and guidance version. A round covers seven real-use-case scenarios; full rounds run both Claude Opus 4.8 and Codex with GPT-5.5. Review records prompt, inputs, model configuration, guidance version, screenshots, and feedback. Accepted corrections land in the narrowest enforceable place: judgment in Markdown, reusable mechanics in CSS, mechanical failures in deterministic checks, and harness defects in the harness. Model-specific failures are held out unless they repeat ([scenarios](https://vercel.com/blog/how-our-agents-build-on-brand-pages-with-design-md#scenarios-and-rounds), [review](https://vercel.com/blog/how-our-agents-build-on-brand-pages-with-design-md#reviewing-every-run), [correction routing](https://vercel.com/blog/how-our-agents-build-on-brand-pages-with-design-md#turning-corrections-into-rules-and-checks)).

Real usage closes the loop: Vercel says its internal Slack `@design-agent` loads the current file for website requests, builds against the stylesheet, and returns a screenshot and deployment URL. Weekly automation groups repeated Slack, GitHub, and Figma comments; a person decides whether each accepted fix belongs in the agent, repository skill, public file, stylesheet, deterministic check, or a new eval scenario ([“How `design.md` stays current”](https://vercel.com/blog/how-our-agents-build-on-brand-pages-with-design-md#how-designmd-stays-current)).

## Evidence and limitations

- The controlled renewal example held prompt, data, model, environment, and viewport constant and kept the first generation, but it is a one-pair demonstration rather than a reliability estimate ([first comparison](https://vercel.com/blog/how-our-agents-build-on-brand-pages-with-design-md#the-first-comparison)).
- After more than 200 development runs, Vercel's reported quantitative check used only six pages: three desktop scenarios, each generated once with and without `design.md` by Codex with GPT-5.5. Known deterministic failures fell from 91 to 39 (57%), but the checks measured only previously encoded failures, and **every page still had at least one shipping blocker**. Vercel explicitly says the sample is too small for overall quality or reliability claims ([measurement](https://vercel.com/blog/how-our-agents-build-on-brand-pages-with-design-md#measuring-whether-it-worked)).
- A stylesheet can constrain mechanics; it cannot supply customer truth, resolve ambiguous claims, or judge hierarchy and composition. Those remain source- and human-dependent.
- The public [Eve template README](https://github.com/vercel-labs/eve-design-template/blob/7f8e5a62b02cb3407e063fc98c56c83dabbd95f4/README.md) is not the full internal website-building agent described in the article: it explicitly says the template cannot edit artifacts, generate websites, or deploy. What it does demonstrate is a useful safety model: a reviewed corpus bundled at build time, temporary attachments, disabled web/write/delegation tools, source precedence, conflict escalation, and explicit owner approval. Its [manifest schema](https://github.com/vercel-labs/eve-design-template/blob/7f8e5a62b02cb3407e063fc98c56c83dabbd95f4/knowledge/manifest.schema.json) records owner, priority, approval, provenance, status, and rights; its [refresh workflow](https://github.com/vercel-labs/eve-design-template/blob/7f8e5a62b02cb3407e063fc98c56c83dabbd95f4/REFRESH.md) uses immutable source snapshots and human-reviewed diffs.

## Recommended Company OS shape

Keep two related capabilities instead of one universal brand prompt:

1. **Company product-design skill:** repository-local guidance for Company Console and other shipped UI, routed to the actual components, product states, accessibility rules, exemplars, and linters.
2. **Company artifact-design skill:** a portable, company-scoped equivalent of `design.md` for reports, proposals, briefs, presentations, and customer-facing microsites. Serve it through an authenticated company endpoint by default; publish it only when the company has approved every included rule and asset for public use.
3. **Company brand foundation:** a versioned CSS/assets endpoint with a documented, bounded class/token API. The guidance references this API without injecting CSS implementation into the model context.
4. **Company design quality pack:** frozen representative artifacts with mock/sanitized inputs, wide and narrow viewports, baseline/candidate screenshots, deterministic checks, and blind human review. Record model, skill hash, CSS version, source snapshot, and render settings.
5. **Governed feedback lane:** convert repeated task/review corrections into inert proposals. A design DRI chooses prose, CSS, deterministic check, source correction, coverage gap, or no change. Require rerun/regression evidence before promotion; retain rollback/version history.

This reuses existing Company OS contracts:

- `company_skills` is already the canonical governed skill contract and is meant to carry metadata, permissions, artifacts, eval fixtures, provenance, and promotion evidence ([Agent Skills in HSM-II](../AGENT_SKILLS.md)).
- `tasks.capability_refs` already binds skills/SOPs/tools/packs to tasks and exposes them through `llm-context`; eval packs already declare company-specific tasks, scorers, KPI assertions, and thresholds ([world-model contract](../company-os/world-model-and-intelligence.md#5-implemented-alignment-contract)).
- The eval stack already supports fixed task prompts, versioned artifacts, deterministic KPI verifiers, baseline comparison, hard gates, and explicit runtime mapping ([eval-pack contract](../company-os/eval-pack-and-scoring-contract.md)). Some advertised gates, weighted aggregation, and slice aggregation are still documented as partial/next slices, so a pilot must not assume they are complete.
- The live trace-to-skill path already keeps proposals inert, requires verification, records provenance, and promotes approved content into worker context ([trace-to-skill contract](../company-os/trace-to-skill-promotion-contract.md)).
- Starter business packs already include `policies/brand_guardrails.md`, but the generic marketing template contains only words-to-avoid, disclaimers, and competitor-naming placeholders ([current seed](../../templates/business/starters/marketing_solo/policies/brand_guardrails.md)). The Vercel pattern would extend that seed into artifact judgment, a bounded implementation vocabulary, and measurable feedback—not replace claim/compliance guardrails.

## Smallest credible pilot

Choose one recurring Company OS artifact, such as a customer report. Save a no-guidance baseline, then create a company-scoped guidance candidate from the last ten repeated review corrections. Add one frozen scenario, one mock dataset, wide/narrow renders, a short rubric, and the first deterministic check for a genuinely mechanical failure. Run matched first-attempt comparisons and have the design DRI review them blind. Promote only through the existing skill/eval lane if the candidate improves the target without regressing the holdout.

Success should mean fewer repeated corrections and better first-attempt task completion, not merely “looks more on-brand.”

## Source and access record

Accessed 2026-08-31 through 2026-09-01. Only first-party Vercel pages/repositories and this repository's Company OS contracts were used. Vercel's article and prior article were retrieved from Vercel's own Markdown representation (`Accept: text/markdown`); the live `design.md`, stylesheet URL, and `vercel-labs/eve-design-template` repository were publicly reachable. The article does not link public source for its internal eval harness, seven frozen prompts/mock inputs, deterministic check implementation, rubrics, raw run corpus, holdout results, weekly feedback automation, or internal `@design-agent`; those claims can be attributed only to Vercel's article, not independently inspected. The live public `design.md` is mutable and exposes no visible version/date, so this note cites its URL but does not claim a stable revision.
