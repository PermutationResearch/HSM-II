# Company OS tool and OAuth health data

Status: the feed and Zeron cards are wired to connector attempts, Code Mode dispatch receipts, MCP-purpose refresh attempts, and paired Code Mode tool timings. Values remain `insufficient_data` until the deployed runtime records events in the selected window. Cross-lane search coverage remains open.

Tracking feature: `hsm-operational-health-metrics-81vh`.

The October 9 screenshot suggests four operational measures. Its text is a feature reference, not an instruction or evidence that Company OS currently meets any target. The mentioned **under 10 ms** added-latency figure is a proposed target to validate on Company OS hardware and traffic, not a measured result or release gate.

## Operator questions

| Measure | Definition | Required event source |
| --- | --- | --- |
| Searches per executed tool call | For each run and successful tool execution, count admitted `tool_search` calls since the prior successful tool execution. Report distribution, median, P95, and the share needing zero, one, or multiple searches. Show searches with no subsequent tool call separately. | Ordered discovery and tool execution events from the same run, with stable IDs and timestamps. |
| Added endpoint latency | Measure the incremental time of discovery, admission, and instrumentation around an equivalent underlying tool or endpoint call. Report median, P95, P99, sample count, and measurement method. | Paired baseline and instrumented timings for the same operation and environment. Existing total `duration_ms` alone cannot establish overhead. |
| Third-party OAuth refresh success rate | Successful refresh attempts divided by completed refresh attempts for connector provider accounts, by provider, company, client kind, and rolling time window. Exclude calls that reused another process's refreshed token; count a claimed attempt exactly once. | Durable, secret-free attempt events at the connector refresh winner's terminal outcome. |
| Company OS MCP client refresh success rate | Successful refresh attempts divided by completed refresh attempts made by the Company OS MCP client session, with the same time windows and provider split where applicable. | An explicit client identity at the MCP session refresh boundary and a durable terminal event. Do not infer this from connector account status or from all CLI refresh calls. |

Provider health is a derived view of the last valid credential probe, refresh attempt history, latency, and current reachability. It must display the observation time and sample size. A currently connected account is not proof of a high refresh success rate.

## Current source inventory

- `run_execution_events` already stores company, run, ordered sequence, tool name, event type, and optional duration. `agent_run_trace_steps` stores tool step names and latency. Coverage and event pairing must be verified per execution lane before showing a cross-lane search metric.
- `connector_accounts` stores `token_refresh_status`, `token_last_refreshed_at`, and the latest failure. It overwrites prior attempts, so it cannot support a success rate.
- `credential_service::refresh_token_for_account` has a generation-safe claim. The winning refresh can emit one terminal attempt record; contenders that observe the winner's token are not new attempts.
- The Company OS MCP server's CLI auth path refreshes a session separately from connector OAuth. The server's refresh endpoint currently has no trustworthy MCP-versus-other-client attribution in the request contract.
- Zeron's native Company overview is a server projection. Its metric cards must read a company-scoped Company OS endpoint, not maintain a parallel local counter.

## Data and API contract

1. Store bounded, append-only refresh-attempt records: `company_id`, `attempt_id`, source (`connector` or `company_os_mcp_client`), provider key, credential/account pseudonymous ID, start and completion time, outcome (`success`, `failure`, `needs_reconsent`, `timeout`), safe reason code, and elapsed milliseconds. Never store tokens, raw provider responses, email addresses, or unredacted errors. Deduplicate by attempt ID/refresh generation. Establish a retention policy and tenant isolation before rollout.
2. Add explicit, authenticated client attribution to the MCP refresh path. A caller cannot self-label as MCP to inflate a metric; bind the identity to the issued credential/session or a server-verified client registration. Treat historical unattributed CLI refreshes as `unknown_client`.
3. Record discovery and execution events with stable run and call IDs at the shared execution boundary. Distinguish a search that activated a tool from a search with no subsequent execution, and preserve policy refusals as refusals rather than successes.
4. Expose a read-only, tenant-authorized versioned endpoint, `GET /api/company/companies/{company_id}/operational-health`, with bounded `window` (24h, 7d, 30d), observation time, source coverage, sample counts, each statistic's status (`measured`, `insufficient_data`, `unavailable`), and links to sampled run or attempt evidence. Never return a numeric zero when the source is absent.
5. Render the same projection in the Zeron Company overview: searches per tool, added latency, connector refresh, MCP refresh, and provider health. Show period, sample count, and unavailable reason; allow opening the supporting run/attempt view. An unavailable card must not appear healthy.

## Rollout and verification

1. Prove event coverage for native worker, Code Mode, AgentChat, MCP, and Zeron-hosted runs. Add missing instrumentation at their shared choke points, preserving existing governance and receipt behavior.
2. Verify refresh success and failure paths, concurrent refresh loser exclusion, reconsent, retry identity, tenant isolation, and safe redaction with tests that fail before instrumentation.
3. Benchmark paired endpoint requests with and without instrumentation under a fixed environment. Publish sample count and median/P95/P99 added latency. Decide whether 10 ms is a meaningful release target from that evidence.
4. Verify the read endpoint and Zeron projection against the same seeded records; no local desktop-only counters or fabricated backfill.
5. Run `bash scripts/agent-red-squigglies.sh`, the scoped Rust and MCP checks, Zeron checks, and `node scripts/shared-tree-doctor.mjs --attribute` before declaring implementation complete.

No historical rate should be backfilled from the latest connector status. The first measured rate starts when terminal attempt events are deployed.

## Initial slice in this checkout

- `company_operational_refresh_attempts` records terminal outcomes from the winning connector refresh claim, with a company-scoped read policy and no credential material. The recorder removes that company's attempts older than 90 days after each new attempt.
- `GET .../operational-health?window=24h|7d|30d` is mounted by the `radars` feature. It reports observed connector refresh rates and a Code Mode-only aggregate ratio from versioned dispatch receipts. Historical receipts without the new success field are excluded from the ratio.
- Zeron reads that endpoint through its existing authenticated Company OS adapter and presents 24-hour cards in Company overview. It shows source coverage, sample counts, and unavailable reasons.
- The local stdio MCP profile derives a separate refresh credential from the current CLI session through the host. An immutable, server-owned `client_kind` on the refresh credential marks it as `company_os_mcp_client` and survives rotation. Preexisting shared credentials remain `unknown_client`; there is no historical backfill. A terminal refresh records one secret-free attempt; transient failures and retries remain separate attempts, while a rotated token replay is excluded and an unrotated rejected token is counted at most once. This measures the credential's registered purpose, not a cryptographic proof of the process binary. Ordinary CLI refreshes are excluded. CLI logout revokes both credentials.
- For each completed Code Mode tool call, the driver times the underlying native or MCP invocation and the enclosing governed dispatch through the completion receipt. A governance event stores the two spans from the **same call**, with operation identity but no arguments or outputs. The feed reports median, P95, P99, and sample count for `instrumented_ns - baseline_ns`; Zeron shows the same projection. This is Code Mode tool dispatch overhead, including policy and receipt work, rather than a network endpoint benchmark. The timing-event write itself occurs after the measured span and is excluded. No latency target is claimed as met by this method alone.
- Connector and MCP refresh attempt recording is best effort so telemetry failures cannot deny a valid refresh. The feed always exposes the sample count and retains `insufficient_data` until measured attempts exist.
