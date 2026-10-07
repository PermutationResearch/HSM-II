# Third-party notices

## RTK 0.49.0

- Source: <https://github.com/rtk-ai/rtk/releases/tag/v0.49.0>
- License: Apache-2.0
- Used by: optional Company OS `bash` output projection in local/native coding-worker lanes
- Scope: The pinned release binary is bundled with the Company OS desktop app; it is not included in the Company OS runtime image. Company OS admits and receipts the original command before RTK rewriting, accepts only rewrites that route changed segments through the configured RTK executable without changing command-list structure, disables RTK telemetry, and falls back to the original command in `auto` mode. RTK does not replace ToolRegistry authority, approvals, sandboxing, timeouts, or Company OS result spilling.

## `@pierre/diffs` 1.2.12

- Source: npm package `@pierre/diffs`
- License: Apache-2.0
- Used by: Company Console `/workspace/review` presentation-only local patch renderer
- Scope: React diff rendering only. Company OS supplies bounded local patch text; the integration does not vendor DiffHub, invoke an upstream fetch proxy, make network requests, mutate files, approve work, or mint governance evidence.
