# Agent context and red-squigglies

Company OS should not try to train every company-specific convention into model weights. The model
is the general engine; the advantage is the live operating layer around it.

## What belongs where

### Not in model weights

- Repo conventions, such as package manager, test layout, generated-file rules, and naming.
- Institutional memory, such as "we tried that in Q3 and here is why it failed."
- Recent changes, such as last week's migration, incident, launch plan, or harness result.
- Internal APIs, vocabulary, product boundaries, and company-specific workflows.

These change too quickly or are too private to depend on internet-scale pretraining.

### In live context

- `AGENTS.md`, skills, docs, and the current conversation.
- Files the agent just read.
- Company memory, task trail, ops overview, and run artifacts.
- Tool search results and full tool schemas loaded only when needed.
- Browser harness snapshots and verification output.

This is "live every turn" context. It should be fetched progressively, not stuffed wholesale into
the prompt.

## Operating rules

1. **Do not stuff the whole company into context.**
   Use memory search, skills, docs, task trail, and tool search so agents fetch the right slice on
   demand.

2. **Prefer skills/scripts before MCP unless portability requires MCP.**
   If there is already a CLI or script, a skill that drives it is usually cheaper and clearer than
   standing up a server. Reach for MCP when there is no CLI, or when the server must own auth,
   process lifetime, schema, transport, or portability across clients without shell/filesystem
   access.

3. **Build agent red-squigglies.**
   The fastest way to improve agents in this repo is not a bigger prompt. It is a tighter feedback
   loop: warn at the moment of the mistake, then feed the warning back into context.

## Red-squigglies hook

Run:

```bash
bash scripts/agent-red-squigglies.sh
```

The script is warning-only by default so it can be used as a PostToolUse hook. Use `--strict` only
when you want warnings to fail a gate.

Current checks:

- Package-manager drift, based on the nearest lockfile. Example: "This workspace uses bun, not npm."
- Source changes without nearby test changes.
- Generated files edited directly instead of regenerated.
- Beginner/product paths leaking lab runtime names.
- Onboarding/front-door changes that should run the browser harness smoke.
- New MCP-server language without a nearby skills/scripts change.

The script should stay small and specific. Add a red-squiggle when an agent repeatedly makes the
same avoidable mistake and the warning can be detected cheaply from the diff.

## Shared-tree attribution

Red-squigglies reports likely drift in the files an agent changed. The shared
worktree doctor answers a different question: whether another concurrent edit
has made the repository structurally unsafe or explains a failure in untouched
code.

Run:

```bash
node scripts/shared-tree-doctor.mjs --attribute
```

Use it when a test fails outside the edited scope and before leaving an edit in
the shared tree. Exit 1 is a fatal shared-tree condition; warnings remain
visible and must be reported but are not automatically failures. Preserve
unrelated dirty files, and never reset or broadly stage them as cleanup.
