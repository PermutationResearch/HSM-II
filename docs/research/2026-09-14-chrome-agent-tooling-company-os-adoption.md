# Chrome agent tooling: Company OS adoption note

Date: 2026-09-14  
Question: What should Company OS adopt from Chrome DevTools for agents and
Modern Web Guidance?  
Evidence labels: **FINDING** states what a cited source says;
**RECOMMENDATION** is the Company OS engineering conclusion.

## Decision

**RECOMMENDATION:** adopt the two projects as one governed web-development
lane, but keep their responsibilities separate:

1. **Chrome DevTools for agents is the browser observation and verification
   adapter.** It should operate a disposable Chrome for Testing profile, expose
   narrowly admitted MCP capabilities, and return screenshots, console/network
   evidence, accessibility data, performance traces, and audit results.
2. **Modern Web Guidance is the progressively disclosed knowledge layer.**
   Import an immutable upstream snapshot as an unpromoted Company OS skill,
   evaluate it against Company Console work, and promote only a reviewed,
   digest-bound version.
3. **A Company OS task composes them:** retrieve relevant guidance, implement a
   change, exercise the real browser, attach the evidence, and settle the run
   through the existing adapter and skill-governance contracts.

This is a good fit because Chrome itself presents the combination as a loop:
run real-time performance audits, inspect accessibility trees, capture console
logs, and then apply targeted modern-web fixes.[C2]

## What the upstream projects provide

- **FINDING — DevTools is an execution/inspection surface, not merely advice.**
  Chrome says agents can interact with a real browser, emulate user flows and
  locations, connect to a live Chrome session for debugging, and run Lighthouse
  accessibility, SEO, and performance audits.[C1] Its official repository adds
  performance traces, network analysis, screenshots, console messages, and
  Puppeteer-backed browser automation; it exposes both MCP and a CLI.[C3]
- **FINDING — Codex has a direct MCP installation path.** Chrome documents
  `codex mcp add chrome-devtools -- npx chrome-devtools-mcp@latest`.[C1]
  `@latest` is an upstream convenience, not a reproducible Company OS identity.
- **FINDING — the browser trust boundary is broad.** The official disclaimer
  says an MCP client can inspect, debug, and modify any data in the attached
  browser or DevTools. It also says performance tooling may send trace URLs to
  the Google CrUX API, usage statistics are enabled by default, and both can be
  disabled (`--no-performance-crux`, `--no-usage-statistics`). Official support
  is limited to Google Chrome and Chrome for Testing.[C3]
- **FINDING — Modern Web Guidance is a skill pack.** Chrome describes it as
  coding-agent skills containing web-platform expertise, best practices, and
  browser-compatibility data. Its examples cover new UI, legacy modernization,
  passkeys and CSP, and Core Web Vitals such as INP and LCP.[C2]
- **FINDING — the guidance is deliberately retrievable.** The official source
  repository provides `search` and `retrieve` CLI commands for targeted guides
  and says its guides are designed to be token-efficient.[C4] That aligns with
  Company OS progressive disclosure rather than injecting the entire corpus
  into every prompt.[R3]
- **FINDING — maturity is explicitly provisional.** Both the Chrome page and
  source repository label Modern Web Guidance an early/preview release and say
  content is still being added.[C2][C4]

## Fit with current Company OS contracts

Company OS already has the correct seams; this should be an integration, not a
new authority path.

- **FINDING — adapters already declare browser and MCP capabilities.** The HSM
  adapter contract also requires permissions, execution mode, transcript,
  artifacts, receipts, and recovery state.[R1]
- **FINDING — portable skills are inputs, not automatically live policy.**
  Company OS can import AgentSkills-style Markdown, while the promoted
  `company_skills` row—with provenance, permissions, expected artifacts, eval
  fixtures, promotion evidence, and a content digest—is authoritative.[R1][R3]
- **FINDING — native desktop control is a different boundary.** The current
  macOS path is company- and principal-bound, allowlists apps, uses signed
  grants, checks a stop file, and records settlement receipts.[R2] Chrome
  DevTools should therefore be a browser adapter behind the same governance
  principles, not be smuggled into the native desktop helper.

## Required Company OS shape

**RECOMMENDATION — browser adapter**

- Pin a reviewed `chrome-devtools-mcp` package version and record package,
  Chrome for Testing, and protocol versions in the adapter manifest and run
  receipt. Do not execute mutable `@latest` in admitted runs.
- Launch one isolated, disposable browser profile per run. Never attach the
  default operator profile. Scope navigation to declared local/test origins by
  default; treat production or authenticated origins as elevated authority.
- Start with the smallest tool set needed for navigation, page inspection,
  screenshots, console/accessibility evidence, and Lighthouse/performance
  auditing. Classify form submission, upload, download, credential entry, and
  other remote mutations separately from read-only inspection.
- Default to `--no-usage-statistics` and `--no-performance-crux`. Any opt-in
  should be an explicit company policy because upstream documents those data
  flows as enabled or possible.[C3]
- Preserve raw browser artifacts outside the prompt and return stable evidence
  handles plus summaries. A settled run should identify the URL/origin,
  viewport/emulation settings, browser and adapter versions, tool calls,
  screenshots, console/network findings, audit output, and any side effects.

**RECOMMENDATION — guidance skill**

- Snapshot a specific upstream commit; store its digest and source provenance.
  Import it with `lifecycle=imported`, not `promoted`, because upstream labels
  the release a preview.[C2][C4]
- Expose search/retrieve as the normal progressive-disclosure path. Bind the
  skill to web implementation, modernization, accessibility, security, and
  performance intents rather than loading it for unrelated work.
- Add Company OS overlays for the supported browser/Baseline target, local
  framework conventions, design system, security policy, and prohibited
  experimental APIs. Upstream guidance informs implementation; project policy
  remains authoritative.
- Promote only after fixed regression cases show that the snapshot improves
  observable browser behavior without introducing compatibility, security,
  accessibility, or performance regressions, matching the existing
  `company_skills` promotion contract.[R1]

## Smallest credible pilot

Limit the first slice to `web/company-console/` on a local test origin:

1. Register a pinned Chrome DevTools MCP adapter in slim/headless mode, using a
   fresh Chrome for Testing profile and telemetry/CrUX disabled.
2. Import a pinned Modern Web Guidance snapshot as an unpromoted skill.
3. Run three frozen tasks: modernize one dialog/popover flow, repair one
   accessibility defect, and diagnose one INP/LCP problem. These task families
   are directly represented in Chrome's examples.[C2]
4. For each task, compare guidance-plus-browser against the current workflow
   using the same code revision, prompt, viewport, browser version, and test
   data.
5. Require a replayable evidence bundle: retrieved guide IDs and digest, patch,
   browser tool transcript, console output, accessibility/Lighthouse result,
   performance trace where applicable, screenshots, and final verifier verdict.

The pilot succeeds when the agent produces a correct patch **and** real-browser
evidence under the declared authority boundary. “The MCP server started” or
“the skill installed” is not an acceptance result.

## Non-negotiable refusal cases

The pilot should fail closed when a task attempts to attach a personal Chrome
profile, navigate outside its origin allowlist, expose credentials or personal
data, mutate a remote site without the corresponding grant, run an unpinned
package/skill revision, or settle without the declared evidence artifacts.
These are Company OS policy recommendations motivated by the upstream browser
data-access disclaimer[C3] and the repository's existing explicit permission,
artifact, receipt, and promotion contracts.[R1][R2]

## Sources

- **[C1]** Chrome for Developers, “Chrome DevTools for agents.”
  <https://developer.chrome.com/docs/devtools/agents>
- **[C2]** Chrome for Developers, “Modern Web Guidance.”
  <https://developer.chrome.com/docs/modern-web-guidance>
- **[C3]** ChromeDevTools, `chrome-devtools-mcp`, official repository README.
  <https://github.com/ChromeDevTools/chrome-devtools-mcp#readme>
- **[C4]** GoogleChrome, `modern-web-guidance-src`, official source repository
  README. <https://github.com/GoogleChrome/modern-web-guidance-src#readme>
- **[R1]** Company OS, “HSM Native Spine,” skill and adapter contracts.
  [Internal source](../company-os/HSM_NATIVE_SPINE.md)
- **[R2]** Company OS, “Desktop local computer control.”
  [Internal source](../company-os/DESKTOP_COMPUTER_CONTROL.md)
- **[R3]** HSM-II, “Agent Skills” and progressive-disclosure contract.
  [Internal source](../AGENT_SKILLS.md)

## Limits

This note evaluates first-party documentation and official repositories; it
does not independently benchmark either upstream project. The Chrome landing
pages are product overviews, not security or reliability proofs. Modern Web
Guidance is explicitly a preview, and neither project has been installed or
executed against Company Console in this research task. The pilot above is the
evidence required before adoption can be claimed complete.
