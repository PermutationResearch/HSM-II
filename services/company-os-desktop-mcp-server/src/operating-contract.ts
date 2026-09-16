export const COMPANY_OS_DESKTOP_MCP_OPERATING_CONTRACT = `This is the separate high-risk Company OS Desktop MCP surface.

It exposes exactly two tools: company_os_desktop_observe and company_os_desktop_computer. It never executes operating-system input itself. Every call crosses the authenticated Company OS control plane, which owns live adapter readiness, safe mode, authorization, immutable observation identity, action claims, settlement, receipts, and post-success desktop-bridge readiness evidence.

Before any desktop action:
1. Call company_os_desktop_observe with the target app's allowed bundle ID for fresh server-recorded state. With several allowed apps, select one explicitly.
2. Use only the immutable frame_id returned by that observation for coordinate actions.
3. Use only the immutable snapshot_id and node_ref returned by an accessibility observation for semantic actions.
4. Never invent, alter, or carry a frame, snapshot, or node reference across an adapter-generation change.
5. Call company_os_desktop_computer with exactly one bounded action.
6. Treat a refusal, stale observation, unhealthy adapter, safe-mode response, partial outcome, or missing receipt as non-completion.

For the local Mac adapter, focus_node with node_ref root focuses the observed app. Observe again before subsequent input. Coordinates are pixels relative to the returned image. Shortcuts accept Command, Cmd, or Meta (for example Meta+Q), Option/Alt, Control/Ctrl, and Shift. Inspect the returned post-action image and accessibility tree to verify the intended result. Event submission alone does not prove that an app handled it. The local adapter refuses non-null postcondition requests; use observation to verify results.

This surface has no shell, command, script, arbitrary executable, or raw adapter endpoint. Do not encode such material into text or node fields. A successful transport response is not authority; only the server-owned authorization and settlement evidence returned by Company OS establishes the recorded outcome.`;
