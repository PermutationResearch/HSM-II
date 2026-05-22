# Guide

Use this site as the **operator-facing handbook** for HSM-II: what the system is, how **Company OS** fits together, and how **agent-chat** drives real work through `hsm_console`.

## Start here

1. **[Company OS & operator chat](./operator-handbook)** — full narrative: capabilities, one-command bring-up, agent-chat flow, skills and recovery. Start with **[In 60 seconds](./operator-handbook#in-60-seconds)** for scope (what this doc covers vs the rest of the repo) and a **do-this / proof** table for humans and LLMs.
2. **[Document hub](./operator-handbook#document-hub)** — on-site **`/guide/reference/…`** + **`/llm/*.md`** markdown, integration benchmark map, **Copy for LLM** blocks, MCP pointers, recommended **skills**.
3. **[Reference](/guide/reference/)** — synced copies of repo `docs/` as **browsable pages** plus **`/llm/*.md`** plain markdown for agents.
4. **Repository** — full tree on [GitHub](https://github.com/PermutationResearch/HSM-II/tree/main/docs).

## Quick commands

```bash
# From repository root — API + Next console + agent-chat
bash scripts/company-os-up.sh
```

```bash
# From repository root — work on this documentation site
cd docs-site && npm install && npm run dev
```

Default URLs after `company-os-up`: console **http://127.0.0.1:3050**, API **http://127.0.0.1:3847**.
