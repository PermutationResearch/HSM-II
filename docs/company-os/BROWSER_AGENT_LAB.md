# Browser Agent Lab

Browser Agent Lab is the Company OS lane for trying browser-local agent work
before giving it authority over company systems.

It now also exposes the Chrome web-engineering loop requested by operators:

- **Chrome DevTools for agents** is a platform MCP connector named
  `chrome_devtools`, launched locally over stdio from a version-pinned package.
- **Modern Web Guidance** is a Company OS skill named `modern-web-guidance`.
- **Verified web loop** joins targeted guidance to live browser inspection and
  then to an evidence receipt; guidance alone is not runtime proof.

It borrows the useful shape from `davideast/inbrowser-agent`:

- browser-local workspace files
- ordered resumable event log
- checkpoint and restore
- sandbox-style tool receipts
- operator-visible proof receipts

The first Company OS implementation lives at:

```text
/workspace/browser-lab
```

## Boundary

This is a lab lane, not a production authority lane.

- No connector secrets go into the browser lab.
- No company data writes happen from the browser lab.
- No reputation/trust is promoted from browser-local work alone.
- Promotion to real Company OS work must pass Beads, policy, reputation,
  approvals, and ToolRegistry enforcement.
- The Chrome MCP server starts headlessly with an isolated temporary profile.
  Company OS disables MCP usage statistics, CrUX URL lookup, and unredacted
  network headers by default. Do not put personal accounts or unrelated private
  data in that browser; the MCP client can inspect and modify everything inside it.
- Chrome tools discovered for a company remain `unvetted` and `propose_only`
  until an operator promotes them. The platform connector being trusted does
  not silently trust every operation it advertises.
- Modern Web Guidance is an upstream preview and is version-pinned. Update the
  pin deliberately with source review and verification rather than following
  `@latest` during a run.

## Chrome workflow

1. Load `modern-web-guidance` and search for the concrete user experience or
   browser problem before editing web code.
2. Retrieve only the relevant Baseline-aware guides and apply their compatibility
   and fallback advice to the repository's support policy.
3. Connect the `chrome_devtools` registry entry and promote only the tools the
   company needs for this workflow.
4. Inspect the real page: DOM/accessibility state plus the relevant console,
   network, emulation, Lighthouse, screenshot, or performance evidence.
5. Make code changes through the governed workspace lane, not by treating a
   browser mutation as a durable source edit.
6. Re-run the focused browser checks and attach the evidence to the run story.

Primary sources:

- [Chrome DevTools for agents](https://developer.chrome.com/docs/devtools/agents)
- [Chrome DevTools MCP](https://github.com/ChromeDevTools/chrome-devtools-mcp)
- [Modern Web Guidance](https://developer.chrome.com/docs/modern-web-guidance)
- [Modern Web Guidance source](https://github.com/GoogleChrome/modern-web-guidance-src)

## Receipts

The lab surfaces the same proof categories the production run timeline is
expected to show:

- browser workspace
- resumable stream
- checkpoint
- policy boundary
- reputation boundary
- Beads task
- evidence
- learning

## Next Slice

The next production slice is a server promotion endpoint:

1. convert the local lab task receipt into a real Beads task
2. attach the browser event log as evidence
3. run `company_task_requires_human` before any mutation
4. route the promoted task through ToolRegistry and reputation gates
5. show the promoted run in VerifiedRunTimeline
