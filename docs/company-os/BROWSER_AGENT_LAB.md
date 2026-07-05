# Browser Agent Lab

Browser Agent Lab is the Company OS lane for trying browser-local agent work
before giving it authority over company systems.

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
