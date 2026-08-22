"use client";

import { useMemo, useState } from "react";
import { LockKeyhole, ShieldCheck, UserCheck } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useDelegations, useGovernanceMutations } from "@/app/lib/governance-admin";
import {
  TASK_MUTATION_SCOPE,
  taskAuthorityDecision,
} from "@/app/lib/durable-workspace-surfaces";

export function ProtectedAssignmentPanel() {
  const { apiBase, companyId } = useWorkspace();
  const [grantor, setGrantor] = useState("operator:owner");
  const [principal, setPrincipal] = useState("");
  const [expiresInHours, setExpiresInHours] = useState("168");
  const delegations = useDelegations(apiBase, companyId);
  const actions = useGovernanceMutations(apiBase, companyId, { principal: grantor.trim() });
  const taskDelegations = (delegations.data ?? []).filter(
    (delegation) => delegation.action_scope === TASK_MUTATION_SCOPE,
  );

  const preview = useMemo(() => ({
    principal: principal.trim() || "unselected",
    actionScope: TASK_MUTATION_SCOPE,
    authority: "broad task mutation authority",
    decision: taskAuthorityDecision(taskDelegations, principal),
  }), [principal, taskDelegations]);

  function addGrant() {
    if (!companyId || !grantor.trim() || !principal.trim()) return;
    actions.grantDelegation.mutate({
      grantor: grantor.trim(),
      grantee: principal.trim(),
      actionScope: TASK_MUTATION_SCOPE,
      expiresInHours: Math.max(1, Number.parseInt(expiresInHours, 10) || 1),
    });
  }

  const error = delegations.error ?? actions.grantDelegation.error;

  return (
    <div className="space-y-6">
      <div className="space-y-2 border-b border-admin-border pb-4">
        <p className="pc-page-eyebrow">Governance</p>
        <h1 className="pc-page-title">Protected task authority</h1>
        <p className="pc-page-desc">
          This durable delegation grants broad task mutation authority. It is not an assignment-only permission or an assignment-topology preview.
        </p>
      </div>

          {!companyId ? <p className="text-sm text-muted-foreground">Select a company to administer protected task authority.</p> : null}
      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_360px]">
        <section className="rounded-xl border border-admin-border bg-card p-4">
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-2"><Label>Grantor</Label><Input value={grantor} onChange={(e) => setGrantor(e.target.value)} placeholder="active owner or admin" /></div>
            <div className="space-y-2"><Label>Task principal</Label><Input value={principal} onChange={(e) => setPrincipal(e.target.value)} placeholder="active agent or binding" /></div>
            <div className="space-y-2"><Label>Action scope</Label><Input value={TASK_MUTATION_SCOPE} readOnly /></div>
            <div className="space-y-2"><Label>Expires in hours</Label><Input type="number" min="1" value={expiresInHours} onChange={(e) => setExpiresInHours(e.target.value)} /></div>
          </div>
          <Button onClick={addGrant} disabled={!companyId || !grantor.trim() || !principal.trim() || actions.grantDelegation.isPending} className="mt-4 gap-2">
            <UserCheck className="size-4" />
            {actions.grantDelegation.isPending ? "Granting…" : "Grant task authority"}
          </Button>
          {error ? <p role="alert" className="mt-3 text-sm text-red-400">{error instanceof Error ? error.message : String(error)}</p> : null}
        </section>

        <aside className="space-y-4">
          <div className="rounded-xl border border-admin-border bg-card p-4">
            <div className="mb-3 flex items-center gap-2"><LockKeyhole className="size-4 text-primary" /><h2 className="text-sm font-semibold">Authority preview</h2></div>
            <pre className="overflow-auto rounded-lg bg-muted p-3 text-xs">{JSON.stringify(preview, null, 2)}</pre>
          </div>
          <div className="rounded-xl border border-admin-border bg-card p-4">
            <div className="mb-3 flex items-center gap-2"><ShieldCheck className="size-4 text-primary" /><h2 className="text-sm font-semibold">Task delegations</h2></div>
            <div className="space-y-2">
              {delegations.isLoading ? <p className="text-sm text-muted-foreground">Loading delegation ledger…</p> : null}
              {!delegations.isLoading && taskDelegations.length === 0 ? <p className="text-sm text-muted-foreground">No durable broad task-authority grants.</p> : null}
              {taskDelegations.map((delegation) => (
                <div key={delegation.id} className="rounded-lg border border-admin-border p-3 text-sm">
                  <div className="flex flex-wrap items-center gap-2"><span className="font-medium">{delegation.grantor} → {delegation.grantee}</span><Badge variant="outline">{delegation.effective ? delegation.status : "ineffective"}</Badge></div>
                  <p className="mt-1 font-mono text-[10px] text-muted-foreground">{delegation.action_scope}</p>
                  <p className="mt-1 text-xs text-muted-foreground">Expires {delegation.expires_at ?? "unknown"}</p>
                </div>
              ))}
            </div>
          </div>
        </aside>
      </div>
    </div>
  );
}
