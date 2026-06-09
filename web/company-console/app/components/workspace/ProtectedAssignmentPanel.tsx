"use client";

import { useMemo, useState } from "react";
import { LockKeyhole, ShieldCheck, UserCheck } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/app/components/ui/select";

type Grant = {
  id: string;
  principal: string;
  scope: string;
  action: string;
  protectedWork: string;
};

export function ProtectedAssignmentPanel() {
  const [principal, setPrincipal] = useState("operator:owner");
  const [scope, setScope] = useState("company");
  const [action, setAction] = useState("assign_protected_task");
  const [protectedWork, setProtectedWork] = useState("production-change");
  const [grants, setGrants] = useState<Grant[]>([
    {
      id: "grant-owner",
      principal: "operator:owner",
      scope: "company",
      action: "assign_protected_task",
      protectedWork: "production-change",
    },
  ]);

  const preview = useMemo(
    () => ({
      principal,
      grant: `${scope}:${action}`,
      protectedWork,
      decision: grants.some((grant) => grant.principal === principal && grant.action === action && grant.protectedWork === protectedWork)
        ? "allowed"
        : "requires_human",
    }),
    [action, grants, principal, protectedWork, scope],
  );

  function addGrant() {
    setGrants((prev) => [{ id: crypto.randomUUID(), principal, scope, action, protectedWork }, ...prev]);
  }

  return (
    <div className="space-y-6">
      <div className="space-y-2 border-b border-admin-border pb-4">
        <p className="pc-page-eyebrow">Governance</p>
        <h1 className="pc-page-title">Protected assignment</h1>
        <p className="pc-page-desc">
          Principal/grant-backed controls for who or what can assign protected work, with explicit preview before a task moves.
        </p>
      </div>

      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_360px]">
        <section className="rounded-xl border border-admin-border bg-card p-4">
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-2">
              <Label>Principal</Label>
              <Input value={principal} onChange={(e) => setPrincipal(e.target.value)} />
            </div>
            <div className="space-y-2">
              <Label>Protected work class</Label>
              <Input value={protectedWork} onChange={(e) => setProtectedWork(e.target.value)} />
            </div>
            <div className="space-y-2">
              <Label>Grant scope</Label>
              <Select value={scope} onValueChange={setScope}>
                <SelectTrigger><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="company">Company</SelectItem>
                  <SelectItem value="project">Project</SelectItem>
                  <SelectItem value="agent">Agent</SelectItem>
                  <SelectItem value="routine">Routine</SelectItem>
                </SelectContent>
              </Select>
            </div>
            <div className="space-y-2">
              <Label>Action</Label>
              <Select value={action} onValueChange={setAction}>
                <SelectTrigger><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="assign_protected_task">Assign protected task</SelectItem>
                  <SelectItem value="release_budgeted_task">Release budgeted task</SelectItem>
                  <SelectItem value="override_verifier">Override verifier</SelectItem>
                </SelectContent>
              </Select>
            </div>
          </div>
          <Button onClick={addGrant} className="mt-4 gap-2">
            <UserCheck className="size-4" />
            Add grant
          </Button>
        </section>

        <aside className="space-y-4">
          <div className="rounded-xl border border-admin-border bg-card p-4">
            <div className="mb-3 flex items-center gap-2">
              <LockKeyhole className="size-4 text-primary" />
              <h2 className="text-sm font-semibold">Assignment preview</h2>
            </div>
            <pre className="overflow-auto rounded-lg bg-muted p-3 text-xs">{JSON.stringify(preview, null, 2)}</pre>
          </div>
          <div className="rounded-xl border border-admin-border bg-card p-4">
            <div className="mb-3 flex items-center gap-2">
              <ShieldCheck className="size-4 text-primary" />
              <h2 className="text-sm font-semibold">Active grants</h2>
            </div>
            <div className="space-y-2">
              {grants.map((grant) => (
                <div key={grant.id} className="rounded-lg border border-admin-border p-3 text-sm">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-medium">{grant.principal}</span>
                    <Badge variant="outline">{grant.scope}</Badge>
                  </div>
                  <p className="mt-1 text-xs text-muted-foreground">{grant.action} · {grant.protectedWork}</p>
                </div>
              ))}
            </div>
          </div>
        </aside>
      </div>
    </div>
  );
}
