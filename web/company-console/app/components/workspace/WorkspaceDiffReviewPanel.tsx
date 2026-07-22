"use client";

import { useMemo, useState } from "react";
import {
  PatchDiff as PierrePatchDiff,
  type SelectedLineRange,
  type ThemesType,
  type VirtualFileMetrics,
} from "@pierre/diffs/react";
import { GitBranch, RotateCcw, SplitSquareHorizontal } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Textarea } from "@/app/components/ui/textarea";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/app/components/ui/tabs";
import {
  getLocalPatchStats,
  isBoundedLocalPatch,
  isCompleteUnifiedPatch,
  localPatchByteLength,
  MAX_LOCAL_PATCH_BYTES,
  splitUnifiedPatchFiles,
} from "./workspace-diff-review-model";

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

// @pierre/diffs resolves highlighting themes through Shiki's bundled-theme
// loaders. A bare `theme: "dark"` is a theme *name* with no registered loader,
// so highlighting rejects ("No valid theme loader registered for \"dark\"") and
// the diff body never paints. The supported shape is a light/dark map of real
// bundled themes plus `themeType: "system"`, which also tracks the Console's
// color-scheme so contrast is correct in both schemes.
const DIFF_THEMES: ThemesType = { dark: "github-dark", light: "github-light" };
const DIFF_THEME_TYPE = "system" as const;

const VIRTUAL_PATCH_METRICS: VirtualFileMetrics = {
  hunkLineCount: 120,
  lineHeight: 20,
  diffHeaderHeight: 36,
  spacing: 8,
};

function selectionLabel(selection: SelectedLineRange | null): string {
  if (!selection) return "No lines selected.";

  const side = selection.side === "deletions" ? "removed" : "added";
  const end = selection.end === selection.start ? `${selection.start}` : `${selection.start}–${selection.end}`;
  return `Selected ${side} line${selection.end === selection.start ? "" : "s"} ${end}.`;
}

export function WorkspaceDiffReviewPanel() {
  const [diff, setDiff] = useState("");
  const [inputError, setInputError] = useState<string | null>(null);
  const [activeFileId, setActiveFileId] = useState<string | null>(null);
  const [selectedLines, setSelectedLines] = useState<SelectedLineRange | null>(null);
  const patchBytes = useMemo(() => localPatchByteLength(diff), [diff]);
  const isUnifiedPatch = useMemo(() => isCompleteUnifiedPatch(diff), [diff]);
  const patchFiles = useMemo(() => splitUnifiedPatchFiles(diff), [diff]);
  const activeFile = patchFiles.find((file) => file.id === activeFileId) ?? patchFiles[0];
  const stats = useMemo(() => getLocalPatchStats(diff), [diff]);

  const updateDiff = (next: string) => {
    if (!isBoundedLocalPatch(next)) {
      setInputError("Local patch input is limited to 512 KiB.");
      return;
    }
    setInputError(null);
    setActiveFileId(null);
    setSelectedLines(null);
    setDiff(next);
  };

  return (
    <div className="space-y-6">
      <div className="space-y-2 border-b border-admin-border pb-4">
        <p className="pc-page-eyebrow">Task review</p>
        <h1 className="pc-page-title">Workspace diff viewer</h1>
        <p className="pc-page-desc">
          Inspect bounded local patch text in unified and split views before it enters a governed review workflow.
        </p>
      </div>

      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_320px]">
        <div className="space-y-4">
          <div className="space-y-2">
            <Textarea
              value={diff}
              onChange={(event) => updateDiff(event.target.value)}
              aria-label="Local unified patch input"
              aria-describedby="workspace-diff-input-help"
              placeholder="Paste a local unified patch to inspect it. No patch leaves this browser."
              className="min-h-36 font-mono text-xs"
            />
            <div id="workspace-diff-input-help" className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
              <span>{inputError ?? "Local presentation only — no fetch, mutation, approval, or evidence action."}</span>
              <span className="font-mono">{Math.ceil(patchBytes / 1024)} / 512 KiB</span>
            </div>
            <div className="flex items-center gap-2">
              <Button variant="outline" size="sm" onClick={() => updateDiff(SAMPLE_DIFF)}>
                Load local fixture
              </Button>
              <Button variant="ghost" size="sm" onClick={() => updateDiff("")} disabled={!diff}>
                Clear patch
              </Button>
            </div>
          </div>
          {patchFiles.length > 0 ? (
            <nav aria-label="Changed files" className="flex flex-wrap gap-2 border-y border-admin-border py-3">
              {patchFiles.map((file) => (
                <Button
                  key={file.id}
                  type="button"
                  size="sm"
                  variant={activeFile?.id === file.id ? "secondary" : "ghost"}
                  aria-current={activeFile?.id === file.id ? "page" : undefined}
                  onClick={() => {
                    setActiveFileId(file.id);
                    setSelectedLines(null);
                  }}
                >
                  {file.label}
                </Button>
              ))}
            </nav>
          ) : null}
          <Tabs defaultValue="unified">
            <TabsList>
              <TabsTrigger value="unified">Unified</TabsTrigger>
              <TabsTrigger value="split">Split</TabsTrigger>
            </TabsList>
            <TabsContent value="unified" className="mt-3 overflow-hidden rounded-xl border border-admin-border bg-card">
              <div
                className="max-h-[520px] overflow-auto motion-reduce:scroll-auto"
                aria-label="Unified local patch preview"
                aria-describedby="workspace-diff-selection-status"
                tabIndex={0}
              >
                {isUnifiedPatch && activeFile ? (
                  <PierrePatchDiff
                    patch={activeFile.patch}
                    metrics={VIRTUAL_PATCH_METRICS}
                    selectedLines={selectedLines}
                    options={{
                      diffStyle: "unified",
                      theme: DIFF_THEMES,
                      themeType: DIFF_THEME_TYPE,
                      overflow: "scroll",
                      enableLineSelection: true,
                      controlledSelection: true,
                      onLineSelected: setSelectedLines,
                    }}
                  />
                ) : diff ? (
                  <div className="min-h-80 p-6 text-sm text-amber-700 dark:text-amber-200">
                    This text is not a complete unified patch. Include file headers and at least one hunk before reviewing it.
                  </div>
                ) : (
                  <div className="min-h-80 p-6 text-sm text-muted-foreground">
                    Paste a bounded local unified patch or load the deterministic fixture to preview it.
                  </div>
                )}
              </div>
            </TabsContent>
            <TabsContent value="split" className="mt-3 overflow-hidden rounded-xl border border-admin-border bg-card">
              <div
                className="max-h-[520px] overflow-auto motion-reduce:scroll-auto"
                aria-label="Split local patch preview"
                aria-describedby="workspace-diff-selection-status"
                tabIndex={0}
              >
                {isUnifiedPatch && activeFile ? (
                  <PierrePatchDiff
                    patch={activeFile.patch}
                    metrics={VIRTUAL_PATCH_METRICS}
                    selectedLines={selectedLines}
                    options={{
                      diffStyle: "split",
                      theme: DIFF_THEMES,
                      themeType: DIFF_THEME_TYPE,
                      overflow: "scroll",
                      enableLineSelection: true,
                      controlledSelection: true,
                      onLineSelected: setSelectedLines,
                    }}
                  />
                ) : diff ? (
                  <div className="min-h-80 p-6 text-sm text-amber-700 dark:text-amber-200">
                    Split review is unavailable until the local input is a complete unified patch.
                  </div>
                ) : (
                  <div className="min-h-80 p-6 text-sm text-muted-foreground">
                    Split review appears after a local patch is supplied.
                  </div>
                )}
              </div>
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
            Presentation-only preview. Diff review here cannot stage, reseed, attach, approve, or alter task state.
          </div>
          <p id="workspace-diff-selection-status" aria-live="polite" className="text-xs text-muted-foreground">
            {selectionLabel(selectedLines)} Select a contiguous range directly in either preview; the selection stays local to this file.
          </p>
          <Button className="w-full gap-2" variant="outline" disabled>
            <RotateCcw className="size-4" />
            Governed actions pending
          </Button>
          <Button className="w-full gap-2" disabled>
            <GitBranch className="size-4" />
            Review evidence pending
          </Button>
        </aside>
      </div>
    </div>
  );
}
