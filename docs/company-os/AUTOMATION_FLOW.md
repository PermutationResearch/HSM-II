# Automation flow: one auditable path from trigger to delivery

Status: first slice landed 2026-10-08. Module: `src/company_os/automation_flow.rs`
(plugin-ring family `external-adapters`). Console: **Integrations → Automation flow**
(`web/company-console/app/components/workspace/AutomationFlowList.tsx`).

## Why

Schedule, poll, webhook, and manual triggers, and governed gateway messages
from Slack, Discord, Telegram, email, and web, already write durable receipts.
Each receipt is admitted into the task ledger, and outbound replies go through
the gateway outbox. Each step had its own ledger and its own view. An operator
who asked "did last night's trigger actually reach the channel?" had to join
four tables by hand.

The automation flow is that join, done once on the server. It is a projection,
not a queue: it owns no mutation and adds no table. The stages and ledgers
stay the same, and they are now shown together.

## Contract

`GET /api/company/companies/:company_id/automation/flows`

| Query | Meaning |
| --- | --- |
| `limit` | 1–200, default 50. |
| `source` | `all` (default), `trigger`, or `gateway`. |
| `subscription_id` | Only that trigger subscription's receipts. |
| `task_id` | Only receipts that admitted that task. |
| `attention` | `true` keeps only flows whose stage needs an operator. |

The response uses schema `hsm.company_os.automation_flow.v1`, and each flow has
four sections and a derived verdict:

| Section | Source ledger |
| --- | --- |
| `source` | `company_trigger_delivery_log` + `company_trigger_subscriptions`, or inbound `company_gateway_events` |
| `admission` | `tasks` (the task the receipt admitted), with `decision` = `task_admitted`, `notice_only`, `no_task_action`, `refused`, `skipped`, `quiet` |
| `run` | `agent_runs` on that task: count and the latest run, linked to its run story |
| `delivery` | `company_gateway_outbox` rows the receipt owns, plus the operator notice (approval id, outbox id) when the receipt was a proactive-check notice |
| `stage`, `needs_attention`, `next_action` | Derived by the pure `derive_stage` function; run terminality comes only from `RunStatus::is_finished` |

All sections are read in one SQL statement under the tenant transaction, so
one MVCC snapshot covers them. The trigger ledgers have no row-level security,
so every read in that statement also filters on `company_id` explicitly.

### Attribution windows

- A **trigger** receipt creates its own task, so it owns every run and outbound row on that task.
- A **gateway** thread reuses one task for every message, so a gateway receipt owns only the runs and outbound rows between it and the next inbound message on the same task.
- A **notice** receipt (`notified`) owns exactly the outbox row its notice queued, and nothing else.

### Stages

| Stage | Needs operator | Next action |
| --- | --- | --- |
| `receipt_failed` | yes | Fix the subscription, then deliver it manually |
| `delivery_failed` | yes | Read the outbox error and resend |
| `run_failed` | yes | Review the failed run's story |
| `task_missing` | yes | Check the task ledger |
| `awaiting_approval` | yes | Approve or reject the outbound message |
| `awaiting_operator` | yes | Answer the run's hand-off |
| `awaiting_run` | yes | Assign or check out the task |
| `delivery_untracked` | yes | The notice says it was queued, but the outbox has no row for it |
| `running` | no | Follow the run story |
| `delivery_pending` | no | Wait for the transport worker to claim and deliver |
| `delivered`, `completed`, `delivery_rejected`, `quiet`, `skipped` | no | — |

A failed outbound message outranks the run state. A message the operator
believes was sent is the most misleading thing a flow can hide.

## Verification

- `bash scripts/cargo-reliable.sh test --lib automation_flow`: unit tests for
  `derive_stage`, and ledger tests that drive the real trigger tick and the
  real notice path (`deliver_check_notice`), then read through the handler.
  These tests cover tenant isolation and the gateway attribution window.
- `node --test scripts/plugin-ring-contract.test.mjs`
- `npm --prefix web/company-console run typecheck`

## Not in this slice (follow-ups)

These ideas came from comparing Company OS with Fluffles. They are recorded
here so the next slices start from the same model.

1. **Run-outcome notifications.** Notices exist only for proactive checks. When
   a task created by a trigger finishes, nothing posts its outcome to a
   registered notice target yet. The next slice should add `notify_on` to
   `create_task` subscriptions, queue the notice through the existing
   `deliver_check_notice` / `queue_outbound_tx` path at run settlement, and
   attribute it to the original receipt in this projection.
2. **Tool-level health and drift.** Connector status and tool-source ingestion
   exist. Per-tool probes, a definition-hash drift signal, and governed repair
   tasks for failing tools do not. Repair tasks should come from the same
   admission path as triggers, so they show up in this flow.
3. **Upgrade as work recovery.** `SECURED_LOCAL_DEPLOYMENT.md` covers protected
   backups and rollback limits. An upgrade acceptance contract should add:
   drain new run admissions, keep inbound receipts durable (the gateway and
   trigger ledgers already are), checkpoint active runs at safe boundaries,
   resume after restart, smoke-test, and restore on failure. "No flow is left
   in `running` without a live run" is a natural acceptance check for this
   projection.
4. **Recoverable next action.** Each automation flow and each run story now
   names its next action. Tasks have no operator-written next-action field
   yet. Adding one to the task ledger would make hand-off and recovery
   readable without opening a run.
