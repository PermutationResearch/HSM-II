"use client";

import { useMemo, useState } from "react";
import { CloudUpload, Download, GitMerge, Upload } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";

type SyncFile = { path: string; local: string; cloud: string; decision: "take_local" | "take_cloud" | "merge" };

export function SyncActivationPanel() {
  const [ref, setRef] = useState("PermutationResearch/HSM-II#company-os-pack");
  const [files, setFiles] = useState<SyncFile[]>([
    { path: "company/tasks.json", local: "12 tasks", cloud: "10 tasks", decision: "merge" },
    { path: "company/routines.json", local: "3 routines", cloud: "2 routines", decision: "take_local" },
    { path: "company/connectors.json", local: "metadata only", cloud: "metadata only", decision: "merge" },
  ]);

  const counts = useMemo(
    () => ({
      merge: files.filter((file) => file.decision === "merge").length,
      local: files.filter((file) => file.decision === "take_local").length,
      cloud: files.filter((file) => file.decision === "take_cloud").length,
    }),
    [files],
  );

  function updateDecision(path: string, decision: SyncFile["decision"]) {
    setFiles((prev) => prev.map((file) => (file.path === path ? { ...file, decision } : file)));
  }

  return (
    <div className="space-y-6">
      <div className="space-y-2 border-b border-admin-border pb-4">
        <p className="pc-page-eyebrow">Portability</p>
        <h1 className="pc-page-title">Local-cloud sync</h1>
        <p className="pc-page-desc">
          Preview conflicts before activation, import/export nested packs, and preserve merge history.
        </p>
      </div>

      <section className="rounded-xl border border-admin-border bg-card p-4">
        <div className="grid gap-3 md:grid-cols-[1fr_auto_auto]">
          <div className="space-y-2">
            <Label>GitHub shorthand or pack ref</Label>
            <Input value={ref} onChange={(e) => setRef(e.target.value)} />
          </div>
          <Button variant="outline" className="mt-auto gap-2">
            <Download className="size-4" />
            Import
          </Button>
          <Button className="mt-auto gap-2">
            <Upload className="size-4" />
            Export
          </Button>
        </div>
      </section>

      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_300px]">
        <section className="space-y-2">
          {files.map((file) => (
            <div key={file.path} className="rounded-xl border border-admin-border bg-card p-4">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div>
                  <p className="font-mono text-sm">{file.path}</p>
                  <p className="mt-1 text-xs text-muted-foreground">local: {file.local} · cloud: {file.cloud}</p>
                </div>
                <div className="flex flex-wrap gap-2">
                  {(["merge", "take_local", "take_cloud"] as const).map((decision) => (
                    <Button
                      key={decision}
                      size="sm"
                      variant={file.decision === decision ? "default" : "outline"}
                      onClick={() => updateDecision(file.path, decision)}
                    >
                      {decision.replace("_", " ")}
                    </Button>
                  ))}
                </div>
              </div>
            </div>
          ))}
        </section>

        <aside className="space-y-3 rounded-xl border border-admin-border bg-card p-4">
          <div className="flex items-center gap-2">
            <GitMerge className="size-4 text-primary" />
            <h2 className="text-sm font-semibold">Activation preview</h2>
          </div>
          <div className="flex flex-wrap gap-2">
            <Badge variant="outline">{counts.merge} merge</Badge>
            <Badge variant="outline">{counts.local} local</Badge>
            <Badge variant="outline">{counts.cloud} cloud</Badge>
          </div>
          <Button className="w-full gap-2">
            <CloudUpload className="size-4" />
            Activate with preview
          </Button>
        </aside>
      </div>
    </div>
  );
}
