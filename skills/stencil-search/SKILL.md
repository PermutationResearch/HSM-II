---
name: stencil-search
description: Verify Blood Agent code-index results against local files and measure search performance in a Stencil port.
---

Use the project runner at `tools/stencil/run`. Start with the smallest fixture containing the expected symbol and one false match. List files with `bfd`, search with `bgrep`, and inspect candidate lines with `bbat`. Compare relative paths and line numbers with the Agent index. Check ignored files and duplicate names before changing scoring. Use `bfzf` for filtering a list of candidates.

For timings, use `bbench` only with a reviewed local command on a disposable fixture. Record index creation separately from warm queries and report the fixture size with `blood-loc`. Keep queries and file contents local.
