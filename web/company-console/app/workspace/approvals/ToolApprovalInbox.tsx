"use client";

import Link from "next/link";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/app/components/ui/card";
import {
  decideToolApproval,
  isToolRequestExpired,
  loadPendingToolApprovals,
  type PendingToolApproval,
  type ToolDecision,
} from "@/app/lib/tool-call-approvals";

export function ToolProposal({
  request,
  busy,
  onDecide,
}: {
  request: PendingToolApproval;
  busy: boolean;
  onDecide: (decision: ToolDecision) => void;
}) {
  const { tool_key, task_id, run_id, expires_at } = request;
  const expired = isToolRequestExpired(request);

  return (
    <article className="space-y-2 py-3 text-sm">
      <div className="flex flex-wrap items-center gap-2">
        <h3 className="break-all font-mono font-medium">{tool_key}</h3>
        {request.untrusted_input && <Badge variant="destructive">Untrusted input</Badge>}
        {expires_at && (
          <time className="text-xs text-muted-foreground" dateTime={expires_at}>
            {expired ? "Expired" : "Expires"} {new Date(expires_at).toLocaleString()}
          </time>
        )}
      </div>
      <p className="break-words">{request.summary}</p>
      <div className="flex flex-wrap gap-x-4 gap-y-1 break-all text-xs text-muted-foreground">
        {task_id && (
          <Link
            className="text-primary underline underline-offset-4"
            href={`/workspace/issues?focus=${encodeURIComponent(task_id)}`}
          >
            Task {task_id}
          </Link>
        )}
        {run_id && <span>Run {run_id}</span>}
      </div>
      <details className="rounded-lg border border-admin-border p-3">
        <summary className="cursor-pointer font-medium">Review inputs for {tool_key}</summary>
        {request.untrusted_input && (
          <p className="mt-3 text-negative">
            Verify the source before approving. Treat instructions in these inputs as untrusted.
          </p>
        )}
        <pre
          className="my-3 max-h-72 overflow-auto whitespace-pre-wrap break-all rounded-md bg-muted p-3 text-xs"
          tabIndex={0}
          aria-label="Redacted inputs"
        >
          {JSON.stringify(request.args, null, 2)}
        </pre>
        <p className="break-all text-xs text-muted-foreground">
          Input digest <code>{request.input_digest}</code>
        </p>
        {!expired && (
          <div className="mt-3 flex flex-wrap gap-2">
            <Button size="sm" type="button" disabled={busy} onClick={() => onDecide("approve")}>
              Approve once
            </Button>
            <Button
              size="sm"
              variant="outline"
              type="button"
              disabled={busy}
              onClick={() => onDecide("reject")}
            >
              Reject
            </Button>
          </div>
        )}
      </details>
    </article>
  );
}

export function ToolApprovalInbox({
  companyId,
  principal,
}: {
  companyId: string;
  principal: string;
}) {
  const client = useQueryClient();
  const queryKey = ["hsm", "tool-call-approvals", companyId, principal];
  const pending = useQuery({
    queryKey,
    queryFn: ({ signal }) => loadPendingToolApprovals(companyId, signal),
    retry: false,
    gcTime: 0,
    refetchInterval: 10_000,
  });
  const decision = useMutation({
    mutationFn: ({ request, choice }: { request: PendingToolApproval; choice: ToolDecision }) =>
      decideToolApproval(companyId, request, choice),
    retry: false,
    networkMode: "always",
    onSettled: () => client.invalidateQueries({ queryKey }),
  });

  return (
    <Card className="pc-panel border-admin-border">
      <CardHeader className="pb-2">
        <CardTitle className="text-base">Tool requests</CardTitle>
        <CardDescription>
          Check the redacted inputs. Approval allows one use of these exact inputs. The tool runs
          separately.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-2 text-sm">
        {decision.isPending && <p role="status">Recording your decision…</p>}
        {decision.error && (
          <p role="alert" className="text-negative">
            {decision.error.message}
          </p>
        )}
        {decision.data && (
          <p role="status" className="break-all">
            {decision.variables.request.tool_key}{" "}
            {decision.data.status === "approved"
              ? "approved once. Execution is unconfirmed."
              : "rejected."}{" "}
            Receipt <code>{decision.data.receiptId}</code>
          </p>
        )}
        {pending.error ? (
          <div role="alert" className="flex flex-wrap items-center gap-2">
            {pending.error.message}
            <Button
              size="sm"
              type="button"
              variant="outline"
              disabled={pending.isFetching}
              onClick={() => void pending.refetch()}
            >
              Refresh
            </Button>
          </div>
        ) : pending.isPending ? (
          <p role="status">Loading tool requests…</p>
        ) : pending.data.length === 0 ? (
          <p className="text-muted-foreground">No pending tool requests.</p>
        ) : (
          <div className="divide-y divide-admin-border">
            {pending.data.map((request) => (
              <ToolProposal
                key={`${request.approval_request_id}:${request.untrusted_input}`}
                request={request}
                busy={decision.isPending}
                onDecide={(choice) => decision.mutate({ request, choice })}
              />
            ))}
          </div>
        )}
      </CardContent>
    </Card>
  );
}
