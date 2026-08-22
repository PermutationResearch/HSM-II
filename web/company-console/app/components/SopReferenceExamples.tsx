"use client";

import { useMemo, useState } from "react";

import { sopReferenceExamples } from "@/app/lib/sop-examples";
import type { SopExampleDocument } from "@/app/lib/sop-examples-types";
import { applyReferenceSopToCompany } from "@/app/lib/apply-reference-sop";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/app/components/ui/collapsible";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/app/components/ui/tabs";

function downloadJson(ex: SopExampleDocument) {
  const blob = new Blob([JSON.stringify(ex, null, 2)], { type: "application/json" });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = ex.jsonFilename;
  a.click();
  URL.revokeObjectURL(a.href);
}

const actorLabel = {
  ai: "Automated",
  human: "Manual",
  both: "Assisted",
} satisfies Record<string, string>;

function SopExampleBody({
  ex,
  apiBase,
  companyId,
  onApplied,
  setCoErr,
}: {
  ex: SopExampleDocument;
  apiBase: string | null;
  companyId: string | null;
  onApplied: (() => Promise<void>) | null;
  setCoErr: ((msg: string | null) => void) | null;
}) {
  const [working, setWorking] = useState(false);
  const canImplement = !!(apiBase && companyId && onApplied && setCoErr);

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h2 className="text-base font-semibold text-white">{ex.title}</h2>
          <p className="mt-1 max-w-3xl text-sm text-gray-500">{ex.summary}</p>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button
            type="button"
            variant="default"
            size="sm"
            className="bg-primary text-primary-foreground"
            disabled={!canImplement || working}
            title={!companyId ? "Select a workspace first" : "Create tasks from this playbook"}
            onClick={() => {
              if (!apiBase || !companyId || !onApplied || !setCoErr) return;
              setWorking(true);
              setCoErr(null);
              void (async () => {
                try {
                  await applyReferenceSopToCompany({ apiBase, companyId, document: ex });
                  await onApplied();
                } catch (e) {
                  setCoErr(e instanceof Error ? e.message : String(e));
                } finally {
                  setWorking(false);
                }
              })();
            }}
          >
            {working ? "Implementing…" : "Implement in workspace"}
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="border-line bg-panel"
            disabled={working}
            onClick={() => downloadJson(ex)}
          >
            Download JSON
          </Button>
        </div>
      </div>
      {!companyId ? (
        <p className="text-xs text-amber-200/90">
          Select a <strong className="font-medium">workspace</strong> to enable{" "}
          <strong className="font-medium">Implement in workspace</strong>.
        </p>
      ) : null}

      <div className="space-y-2">
        {ex.phases.map((p, idx) => (
          <Card key={p.id} className="border-line bg-panel">
            <CardHeader className="pb-2">
              <div className="flex flex-wrap items-center gap-2">
                <span className="flex size-5 items-center justify-center rounded-full bg-primary/20 text-[10px] font-bold text-primary">
                  {idx + 1}
                </span>
                <CardTitle className="text-sm">{p.name}</CardTitle>
                <Badge variant="secondary" className="text-[10px]">
                  {actorLabel[p.actor] ?? p.actor}
                </Badge>
              </div>
            </CardHeader>
            <CardContent className="space-y-2 text-xs text-gray-400">
              <p className="leading-relaxed text-gray-300">{p.sop_logic}</p>
              <ul className="list-inside list-disc space-y-0.5">
                {p.actions.map((a, i) => (
                  <li key={i}>{a}</li>
                ))}
              </ul>
              {(p.resolution || p.escalation) && (
                <div className="mt-1 flex flex-wrap gap-x-4 gap-y-1 text-[11px]">
                  {p.resolution ? (
                    <span><span className="text-ok font-medium">Done:</span> {p.resolution}</span>
                  ) : null}
                  {p.escalation ? (
                    <span><span className="text-warn font-medium">Escalation:</span> {p.escalation}</span>
                  ) : null}
                </div>
              )}
            </CardContent>
          </Card>
        ))}
      </div>

      <Collapsible>
        <CollapsibleTrigger className="flex items-center gap-1.5 text-xs text-gray-500 hover:text-gray-300">
          <span className="text-[10px]">▶</span> Technical details ({ex.interaction_log.suggested_events.length} log events, {ex.phases.length} API hooks)
        </CollapsibleTrigger>
        <CollapsibleContent className="mt-3 space-y-3">
          <Card className="border-line bg-panel">
            <CardHeader className="pb-2">
              <CardTitle className="text-sm">Log events</CardTitle>
              <p className="text-xs text-gray-500">{ex.interaction_log.description}</p>
            </CardHeader>
            <CardContent>
              <ul className="space-y-1.5 text-xs text-gray-400">
                {ex.interaction_log.suggested_events.map((ev, i) => (
                  <li key={i} className="rounded border border-line/60 bg-ink/40 px-2 py-1.5">
                    <span className="font-mono text-[10px] text-primary">{ev.action}</span>
                    <span className="text-gray-600"> · </span>
                    <span className="text-gray-500">{ev.payload_summary}</span>
                  </li>
                ))}
              </ul>
            </CardContent>
          </Card>
          <Card className="border-line bg-panel">
            <CardHeader className="pb-2">
              <CardTitle className="text-sm">API hooks per step</CardTitle>
            </CardHeader>
            <CardContent className="space-y-2 text-xs">
              {ex.phases.map((p) => (
                <div key={p.id}>
                  <p className="text-[10px] font-medium text-gray-400">{p.name}</p>
                  <ul className="mt-0.5 space-y-0.5 font-mono text-[10px] text-gray-500">
                    {p.company_os.map((c, i) => (
                      <li key={i}>{c}</li>
                    ))}
                  </ul>
                </div>
              ))}
            </CardContent>
          </Card>
        </CollapsibleContent>
      </Collapsible>
    </div>
  );
}

export type SopReferenceExamplesProps = {
  apiBase: string | null;
  companyId: string | null;
  onApplied: (() => Promise<void>) | null;
  setCoErr: ((msg: string | null) => void) | null;
  additionalExamples?: SopExampleDocument[];
  value?: string;
  onValueChange?: (value: string) => void;
};

export function SopReferenceExamples({
  apiBase = null,
  companyId = null,
  onApplied = null,
  setCoErr = null,
  additionalExamples = [],
  value,
  onValueChange,
}: Partial<SopReferenceExamplesProps> = {}) {
  const builtinIds = useMemo(() => new Set(sopReferenceExamples.map((x) => x.id)), []);
  const allExamples = useMemo(
    () => [...sopReferenceExamples, ...additionalExamples],
    [additionalExamples]
  );
  const defaultTab = sopReferenceExamples[0]?.id ?? "customer_complaint";

  return (
    <Tabs value={value} onValueChange={onValueChange} defaultValue={defaultTab} className="w-full">
      <TabsList className="mb-4 flex max-h-48 h-auto min-h-10 w-full flex-wrap justify-start gap-1 overflow-y-auto bg-muted/50 p-1">
        {allExamples.map((ex) => (
          <TabsTrigger
            key={ex.id}
            value={ex.id}
            title={ex.title}
            className="px-2.5 py-1.5 text-[11px] data-[state=active]:bg-primary data-[state=active]:text-primary-foreground"
          >
            <span className="inline-flex items-center gap-1">
              {ex.tab_label}
              {!builtinIds.has(ex.id) ? (
                <Badge variant="outline" className="px-1 py-0 text-[9px] font-normal">
                  yours
                </Badge>
              ) : null}
            </span>
          </TabsTrigger>
        ))}
      </TabsList>
      {allExamples.map((ex) => (
        <TabsContent key={ex.id} value={ex.id} className="mt-0">
          <SopExampleBody
            ex={ex}
            apiBase={apiBase}
            companyId={companyId}
            onApplied={onApplied}
            setCoErr={setCoErr}
          />
        </TabsContent>
      ))}
    </Tabs>
  );
}
