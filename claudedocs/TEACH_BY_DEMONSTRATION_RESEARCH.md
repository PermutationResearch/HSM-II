# Teach-by-Demonstration for a Governed Agent OS — Literature Synthesis

Date: 2026-09-01. Compiled from a web-research pass (arXiv IDs cited inline;
2026 preprints are author-reported, not independently replicated).

## Headline finding

The bottleneck in skill libraries is NOT authoring — it's lifecycle
management. On SkillsBench, LLM-authored skills delivered **+0.0pp** over a
no-skill baseline while human-curated skills delivered **+16.2pp**
("Library Drift", arXiv:2605.19576, Amazon Science). Unmanaged libraries
silently rot: retrieval degrades, false-positive injections accumulate.
The literature's fix ("Ratchet", arXiv:2605.22148): outcome-driven
retirement + bounded active-skill cap + compose-over-mint bias + pattern
canonicalization. **This is a validation of Company OS's governance-first
posture** — the receipted/admission-checked substrate is exactly the missing
lifecycle layer, and demo-capture is the missing immediacy layer. Neither
replaces the other.

## The lineage in one paragraph

Classic PBD (SUGILITE CHI'17, CoScripter/Koala CHI'07, Ringer OOPSLA'16)
solved capture but hit a generalization ceiling: parameter inference, loop
detection, element re-identification. LLM-era work solves those by prompting
instead of symbolic synthesis: Agent Workflow Memory (arXiv:2409.07429)
induces parameterized NL workflows from trajectories (+24.6% WebArena);
Synapse (ICLR'24) adds trajectory-as-exemplar retrieval; AutoManual
(NeurIPS'24) gets 97.4% ALFWorld from ONE demo via a Planner/Builder/
Formulator split producing a human-readable manual; Voyager stores skills
as executable code; SkillWeaver (arXiv:2504.07079) distills practice into
typed APIs (+31.8% WebArena, transfers to weaker agents).

## Representation verdict

Dual-layer wins: a human-readable NL "manual" (what a person names, reviews,
approves — the admission artifact) on top of a parameterized executable
layer (what the replay engine runs — the versioned, receipted artifact).
AutoManual's Formulator and SkillWeaver's API layer both converge here.

## Robust replay (the part Grok Bot's docs admit is fragile)

- Single-version demos generalize very poorly across UI drift: TimeWarp
  (arXiv:2603.04949) shows sharp degradation across UI eras; GUI-Robust
  (NeurIPS D&B'25) shows >17.5% success drop under perturbation.
- Consensus lever: semantic grounding — accessibility tree roles/names, not
  pixels or CSS/XPath (Ringer's "target the interface, not the
  implementation", now LUMOS arXiv:2606.30697 etc.).
- Self-healing ladder from test automation: recorded selector → role →
  test-id → ARIA label → text → LLM grounding as costed last resort.
  **Every fallback tier crossed is drift evidence — receipt it.**

## Verification hybrids (the Company OS-shaped thread)

- Audited Skill-Graph Self-Improvement (arXiv:2512.23760) is Company OS's
  architecture arrived at independently: skills carry pre/postconditions;
  a verifier checks postconditions; a SEPARATE auditor reviews the trace;
  every run emits a hashed evidence bundle; verifiable rewards drive
  promotion/demotion with quarantine on repeated audit failure.
- VerificAgent (arXiv:2506.02539): guard outcomes at critical decision
  points, not per-action monitoring.
- Prefer postcondition/outcome checks over learned step-level process reward
  models — agent-step PRMs are more reward-hackable (AgentPRM
  arXiv:2511.08325; AgentProcessBench arXiv:2603.14465).
- "Know When to Trust the Skill" (arXiv:2604.16753): new skills start on
  probation — HITL-gated every replay until N audited successes.
- SkillGuard (arXiv:2605.10990): detect drift by CONTRACT ROLE (is the
  changed thing a load-bearing precondition?) not raw diff — naive
  diff-everything monitors hit ~40% false positives.

## Design implications for Company OS "teach a task"

1. Capture NL intent WITH the trajectory at record time (SUGILITE's lesson)
   — ask what the demonstrator is doing, not just what they clicked.
2. Induce a dual-layer artifact: NL manual (admission/review/naming) +
   parameterized executable procedure (versioned, receipted).
3. Replay with the semantic-grounding fallback ladder; receipt every
   fallback crossing as drift evidence.
4. Mine assertions from the demo itself as replay guards; verify
   postconditions with verifier + independent auditor (two checks, not one).
5. Probation gate: fresh skills are HITL-approved per replay until N
   audited successes; then lighter-touch. Pure extension of existing
   admission machinery.
6. Outcome-driven, bounded lifecycle: active-skill cap, retire on repeated
   audit failure, canonicalize/dedupe before admission, compose-over-mint.
   (The quality ratchet + quality packs already mine outcomes — feed skill
   replays through the same pipeline.)
7. Contract-role drift detection to trigger "needs re-demonstration"
   without alert fatigue.
8. Every replay emits an evidence bundle consumed by the existing
   self-improvement loop — demo for immediacy, outcome mining for rigor,
   receipts for audit: one lifecycle, not three systems.

## Fit with existing beads/surfaces

- The self-improvement loop (generate→replay→apply→measure→rollback) is the
  promotion/demotion engine the literature says is the hard part — already
  built. What's missing is only the capture front-end (record trajectory +
  NL intent) and the induction step (trajectory → dual-layer skill draft).
- company_os_quality_promotion_preview is the natural admission surface for
  a demo-induced skill draft ("preview is not approval" invariant holds).
- Attune CDP injection + browser tooling is a plausible capture substrate
  for web demos; the computer-use teach_step/teach_batch tools model the
  record loop.
