"use client";

import { Loader2 } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { useAutomationFlows } from "@/app/lib/hsm-queries";
import type { HsmAutomationFlow, HsmAutomationFlowStage } from "@/app/lib/automation-flow";

type Props = {
  apiBase: string;
  companyId: string;
};

const STAGE_LABEL = {
  receipt_failed: "Trigger failed",
  delivery_failed: "Delivery failed",
  run_failed: "Run failed",
  task_missing: "Task missing",
  awaiting_approval: "Awaiting approval",
  awaiting_operator: "Awaiting operator",
  awaiting_run: "Awaiting run",
  delivery_untracked: "Delivery untracked",
  running: "Running",
  delivery_pending: "Delivery pending",
  delivered: "Delivered",
  completed: "Completed",
  delivery_rejected: "Send rejected",
  quiet: "Quiet",
  skipped: "Skipped",
} as const satisfies Record<HsmAutomationFlowStage, string>;

function sourceLine(flow: HsmAutomationFlow): string {
  if (flow.source_kind === "gateway") {
    return `${flow.source_detail ?? "gateway"} message`;
  }
  const kind = flow.source_detail ?? "trigger";
  return flow.action_type ? `${kind} trigger → ${flow.action_type}` : `${kind} trigger`;
}

function detailLine(flow: HsmAutomationFlow): string {
  const parts: string[] = [];
  if (flow.task_title) {
    parts.push(flow.task_state ? `${flow.task_title} (${flow.task_state})` : flow.task_title);
  }
  if (flow.run_status) {
    parts.push(flow.run_total > 1 ? `run ${flow.run_status} (${flow.run_total} runs)` : `run ${flow.run_status}`);
  }
  if (flow.delivery_status) {
    const delivery = `${flow.delivery_platform ?? "outbound"} ${flow.delivery_status}`;
    parts.push(flow.delivery_error ? `${delivery}: ${flow.delivery_error}` : delivery);
  } else if (flow.notice_status) {
    parts.push(`notice ${flow.notice_status.replace(/_/g, " ")}`);
  }
  return parts.join(" · ");
}

/**
 * One row per trigger or gateway receipt, followed through governed admission,
 * the latest run, and outbound delivery. Read-only: actions stay on their own
 * surfaces (approvals, run story, the trigger list above).
 */
export function AutomationFlowList({ apiBase, companyId }: Props) {
  const { data, isLoading, error } = useAutomationFlows(apiBase, companyId);
  const flows = data?.flows ?? [];
  const attention = flows.filter((flow) => flow.needs_attention).length;

  return (
    <div data-testid="automation-flow-list">
      <div className="mb-2 flex items-center justify-between gap-2">
        <p className="text-sm font-medium">Automation flow</p>
        {flows.length > 0 ? (
          <span className="text-xs text-muted-foreground">
            {attention > 0 ? `${attention} need attention` : "nothing needs attention"}
          </span>
        ) : null}
      </div>
      <p className="mb-2 text-xs text-muted-foreground">
        Each trigger or inbound message, the task it admitted, its latest run, and what was sent.
      </p>
      {isLoading ? <Loader2 className="h-6 w-6 animate-spin" /> : null}
      {error ? (
        <p className="text-xs text-destructive">Could not load automation flow: {error.message}</p>
      ) : null}
      {!isLoading && !error && flows.length === 0 ? (
        <p className="text-xs text-muted-foreground">No trigger deliveries or inbound messages yet.</p>
      ) : null}
      <ul className="max-h-72 space-y-2 overflow-y-auto text-xs">
        {flows.map((flow) => {
          const details = detailLine(flow);
          return (
            <li key={flow.flow_id} className="rounded-md border border-border px-2 py-1.5">
              <div className="flex flex-wrap items-center gap-2">
                <Badge variant={flow.needs_attention ? "destructive" : "secondary"}>
                  {STAGE_LABEL[flow.stage]}
                </Badge>
                <span className="font-medium">{sourceLine(flow)}</span>
                <span className="font-mono text-muted-foreground">{flow.received_at}</span>
              </div>
              {details ? <p className="mt-1 text-muted-foreground">{details}</p> : null}
              {flow.source_error ? <p className="mt-1 text-destructive">{flow.source_error}</p> : null}
              {flow.next_action_label ? <p className="mt-1">Next: {flow.next_action_label}</p> : null}
            </li>
          );
        })}
      </ul>
    </div>
  );
}
