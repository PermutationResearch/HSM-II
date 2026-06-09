"use client";

import { useMemo, useState } from "react";
import { GitBranch, RotateCcw, SplitSquareHorizontal } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Textarea } from "@/app/components/ui/textarea";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/app/components/ui/tabs";

const SAMPLE_DIFF = `diff --git a/app/example.ts b/app/example.ts
--- a/app/example.ts
+++ b/app/example.ts
@@ -1,4 +1,5 @@
 export function status() {
-  return "draft";
+  return "reviewed";
 }
+// Evidence linked to task run
`;

function classifyLine(line: string) {
  if (line.startsWith("+++") || line.startsWith("---")) return "meta";
  if (line.startsWith("+")) return "add";
  if (line.startsWith("-")) return "remove";
  if (line.startsWith("@@") || line.startsWith("diff --git")) return "hunk";
  return "context";
}

export function WorkspaceDiffReviewPanel() {
  const [diff, setDiff] = useState(SAMPLE_DIFF);
  const lines = useMemo(() => diff.split("\n"), [diff]);
  const stats = useMemo(
    () => ({
      added: lines.filter((line) => classifyLine(line) === "add").length,
      removed: lines.filter((line) => classifyLine(line) === "remove").length,
      files: lines.filter((line) => line.startsWith("diff --git")).length,
    }),
    [lines],
  );

  return (
    <div className="space-y-6">
      <div className="space-y-2 border-b border-admin-border pb-4">
        <p className="pc-page-eyebrow">Task review</p>
        <h1 className="pc-page-title">Workspace diff viewer</h1>
        <p className="pc-page-desc">
          Review task/run changes with unified and split views, conflict notes, and recovery actions before approving work.
        </p>
      </div>

      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_320px]">
        <div className="space-y-4">
          <Textarea value={diff} onChange={(e) => setDiff(e.target.value)} className="min-h-36 font-mono text-xs" />
          <Tabs defaultValue="unified">
            <TabsList>
              <TabsTrigger value="unified">Unified</TabsTrigger>
              <TabsTrigger value="split">Split</TabsTrigger>
            </TabsList>
            <TabsContent value="unified" className="mt-3 overflow-hidden rounded-xl border border-admin-border bg-card">
              <div className="max-h-[520px] overflow-auto font-mono text-xs">
                {lines.map((line, index) => {
                  const kind = classifyLine(line);
                  return (
                    <div
                      key={`${index}-${line}`}
                      className={
                        kind === "add"
                          ? "bg-emerald-500/10 text-emerald-800 dark:text-emerald-200"
                          : kind === "remove"
                            ? "bg-rose-500/10 text-rose-800 dark:text-rose-200"
                            : kind === "hunk"
                              ? "bg-sky-500/10 text-sky-800 dark:text-sky-200"
                              : "text-muted-foreground"
                      }
                    >
                      <span className="inline-block w-10 select-none border-r border-admin-border px-2 text-right opacity-60">{index + 1}</span>
                      <span className="px-3">{line || " "}</span>
                    </div>
                  );
                })}
              </div>
            </TabsContent>
            <TabsContent value="split" className="mt-3 grid gap-3 md:grid-cols-2">
              {["Before", "After"].map((title, column) => (
                <div key={title} className="overflow-hidden rounded-xl border border-admin-border bg-card">
                  <div className="border-b border-admin-border px-3 py-2 text-xs font-medium">{title}</div>
                  <div className="max-h-[520px] overflow-auto font-mono text-xs">
                    {lines
                      .filter((line) => (column === 0 ? !line.startsWith("+") : !line.startsWith("-")))
                      .map((line, index) => (
                        <div key={`${title}-${index}-${line}`} className="px-3 py-0.5 text-muted-foreground">
                          {line.replace(/^[-+]/, " ") || " "}
                        </div>
                      ))}
                  </div>
                </div>
              ))}
            </TabsContent>
          </Tabs>
        </div>

        <aside className="space-y-3 rounded-xl border border-admin-border bg-card p-4">
          <div className="flex items-center gap-2">
            <SplitSquareHorizontal className="size-4 text-primary" />
            <h2 className="text-sm font-semibold">Review summary</h2>
          </div>
          <div className="flex flex-wrap gap-2">
            <Badge variant="outline">{stats.files} files</Badge>
            <Badge variant="outline" className="text-emerald-600">+{stats.added}</Badge>
            <Badge variant="outline" className="text-rose-600">-{stats.removed}</Badge>
          </div>
          <div className="rounded-lg border border-amber-500/30 bg-amber-500/10 p-3 text-xs leading-relaxed text-amber-700 dark:text-amber-200">
            Conflict preview: no destructive reseed should run until the operator reviews diff and recovery notes.
          </div>
          <Button className="w-full gap-2" variant="outline">
            <RotateCcw className="size-4" />
            Stage reseed plan
          </Button>
          <Button className="w-full gap-2">
            <GitBranch className="size-4" />
            Attach to task review
          </Button>
        </aside>
      </div>
    </div>
  );
}
