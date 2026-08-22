"use client";

import { useEffect, useMemo, useState } from "react";
import { ArrowRight, BookOpen, PenSquare } from "lucide-react";
import { SopComposerPanel } from "@/app/components/SopComposerPanel";
import { SopReferenceExamples } from "@/app/components/SopReferenceExamples";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/app/components/ui/tabs";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { sopReferenceExamples } from "@/app/lib/sop-examples";
import type { SopExampleDocument } from "@/app/lib/sop-examples-types";
import { loadCustomSops } from "@/app/lib/sop-storage";

export default function WorkspacePlaybooksPage() {
  const { apiBase, companyId, companies, refreshWorkspace } = useWorkspace();
  const companyRow = companies.find((c) => c.id === companyId);
  const [customSops, setCustomSops] = useState<SopExampleDocument[]>([]);
  const [coErr, setCoErr] = useState<string | null>(null);
  const [activeTab, setActiveTab] = useState<"library" | "create">("library");
  const [selectedExampleId, setSelectedExampleId] = useState<string>(sopReferenceExamples[0]?.id ?? "customer_complaint");

  useEffect(() => {
    if (!companyId) {
      setCustomSops([]);
      return;
    }
    setCustomSops(loadCustomSops(companyId));
  }, [companyId]);

  const featuredExamples = useMemo(() => sopReferenceExamples.slice(0, 3), []);

  return (
    <div className="space-y-6">
      <div>
        <p className="pc-page-eyebrow">Procedures</p>
        <h1 className="pc-page-title">Playbooks</h1>
        <p className="pc-page-desc">
          Playbooks turn repeatable work into clear steps your team and agents can run the same way every time.
        </p>
      </div>
      {coErr ? (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm text-destructive-foreground">
          {coErr}
        </div>
      ) : null}
      {!companyId ? (
        <p className="pc-page-desc rounded-lg border border-amber-900/40 bg-amber-950/20 px-4 py-3 text-sm text-amber-100/90">
          Select a company in the header to author SOPs and playbooks.
        </p>
      ) : (
        <>
          <div className="rounded-xl border border-admin-border bg-black/10 p-4">
            <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">What playbooks help with</p>
            <div className="mt-3 grid gap-3 md:grid-cols-3">
              {featuredExamples.map((example) => (
                <button
                  key={example.id}
                  type="button"
                  onClick={() => {
                    setActiveTab("library");
                    setSelectedExampleId(example.id);
                  }}
                  className="rounded-xl border border-admin-border bg-[#111111] p-4 text-left transition-colors hover:bg-white/[0.04]"
                >
                  <p className="text-sm font-medium text-foreground">{example.title}</p>
                  <p className="mt-2 line-clamp-3 text-sm leading-relaxed text-muted-foreground">{example.summary}</p>
                  <div className="mt-3 flex items-center gap-2 text-xs text-[#79b8ff]">
                    <span>Use this playbook</span>
                    <ArrowRight className="size-3.5" aria-hidden />
                  </div>
                </button>
              ))}
            </div>
            <div className="mt-4 flex flex-wrap gap-2">
              <button
                type="button"
                onClick={() => setActiveTab("library")}
                className="inline-flex items-center gap-2 rounded-lg border border-admin-border bg-[#111111] px-3 py-2 text-sm text-foreground transition-colors hover:bg-white/[0.04]"
              >
                <BookOpen className="size-4" aria-hidden />
                Browse templates
              </button>
              <button
                type="button"
                onClick={() => setActiveTab("create")}
                className="inline-flex items-center gap-2 rounded-lg border border-admin-border bg-[#111111] px-3 py-2 text-sm text-foreground transition-colors hover:bg-white/[0.04]"
              >
                <PenSquare className="size-4" aria-hidden />
                Create from scratch
              </button>
            </div>
          </div>

          <Tabs value={activeTab} onValueChange={(value) => {
            /* SAFETY: Tabs only emits the two values rendered by this component. */
            if (value === "library" || value === "create") setActiveTab(value);
          }} className="w-full">
            <TabsList variant="line" className="mb-4 w-full max-w-md justify-start">
              <TabsTrigger value="library">Library</TabsTrigger>
              <TabsTrigger value="create">Create</TabsTrigger>
            </TabsList>

            <TabsContent value="library" className="mt-0">
              <div>
                <h2 className="mb-2 text-sm font-semibold text-foreground">Pick a playbook and run it</h2>
                <p className="mb-4 max-w-3xl text-xs leading-relaxed text-muted-foreground">
                  Open a template, skim the steps, then use <strong className="font-medium text-foreground">Implement in workspace</strong> to turn it into tasks.
                </p>
                <SopReferenceExamples
                  apiBase={apiBase}
                  companyId={companyId}
                  onApplied={async () => {
                    await refreshWorkspace();
                  }}
                  setCoErr={setCoErr}
                  additionalExamples={customSops}
                  value={selectedExampleId}
                  onValueChange={setSelectedExampleId}
                />
              </div>
            </TabsContent>

            <TabsContent value="create" className="mt-0">
              <div>
                <h2 className="mb-2 text-sm font-semibold text-foreground">Write a new playbook</h2>
                <p className="mb-4 max-w-3xl text-xs leading-relaxed text-muted-foreground">
                  Start from scratch or copy an example, then save it here for the team to reuse later.
                </p>
                <SopComposerPanel
                  apiBase={apiBase}
                  companyId={companyId}
                  contextMarkdown={companyRow?.context_markdown}
                  hsmiiHome={companyRow?.hsmii_home}
                  referenceExamples={sopReferenceExamples}
                  onCustomSopsChanged={setCustomSops}
                  onApplied={async () => {
                    await refreshWorkspace();
                  }}
                  setCoErr={setCoErr}
                />
              </div>
            </TabsContent>
          </Tabs>
        </>
      )}
    </div>
  );
}
