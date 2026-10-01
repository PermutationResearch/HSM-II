"use client";

import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Card, CardContent } from "@/app/components/ui/card";
import { Skeleton } from "@/app/components/ui/skeleton";
import { Tabs, TabsList, TabsTrigger } from "@/app/components/ui/tabs";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { AttentionsDreamsPanel } from "@/app/components/console/AttentionsDreamsPanel";
import { IntelligenceSelfImprovementTab } from "@/app/components/workspace/intelligence/IntelligenceSelfImprovementTab";
import { IntelligencePromoteTab } from "@/app/components/workspace/intelligence/IntelligencePromoteTab";
import { IntelligenceMemoryTab } from "@/app/components/workspace/intelligence/IntelligenceMemoryTab";
import { IntelligenceDbCxoTab } from "@/app/components/workspace/intelligence/IntelligenceDbCxoTab";
import { IntelligenceGoalsTab } from "@/app/components/workspace/intelligence/IntelligenceGoalsTab";
import { IntelligenceActivityTab } from "@/app/components/workspace/intelligence/IntelligenceActivityTab";
import {
  useIntelligenceGoalMutation,
  useIntelligenceImprovementMutations,
  useIntelligenceMemoryMutations,
  useIntelligencePromotionMutations,
} from "@/app/components/workspace/intelligence/useIntelligenceMutations";
import {
  useCompanyGoals,
  useCompanyIntelligenceSummary,
  useMemoryArtifacts,
  useMemoryInspect,
  useSelfImprovementProposals,
  useSelfImprovementSummary,
  useStorePromotions,
} from "@/app/lib/hsm-queries";
import {
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";
import type { HsmMemoryMatch } from "@/app/lib/hsm-api-types";

function formatUsd(n: number): string {
  if (!Number.isFinite(n)) return "—";
  return new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", maximumFractionDigits: 2 }).format(n);
}

type BulkParseResult = { items: JsonValue[] | null; error: string | null };
type MemoryRetrievalResponse = {
  matches?: HsmMemoryMatch[];
  meta?: JsonObject;
  error?: string;
};
type MemoryMetricsResponse = {
  artifact_status_counts?: Array<{ status: string; count: number }>;
  chunk_embeddings_ready?: number;
  error?: string;
};

function tryParseArray(input: string): BulkParseResult {
  if (!input.trim()) return { items: null, error: null };
  try {
    const parsed: JsonValue = JSON.parse(input);
    if (!Array.isArray(parsed)) {
      return { items: null, error: "Expected a JSON array." };
    }
    return { items: parsed, error: null };
  } catch {
    return { items: null, error: "Invalid JSON." };
  }
}

// ── Page ──────────────────────────────────────────────────────────────────

export default function IntelligencePage() {
  const qc = useQueryClient();
  const { apiBase, companyId, companies } = useWorkspace();
  const companyLabel = companies.find((c) => c.id === companyId)?.display_name ?? null;

  const { data: intel, isLoading: intelLoading, error: intelError } = useCompanyIntelligenceSummary(
    apiBase,
    companyId,
  );

  const { data: goals = [], isLoading: goalsLoading, error: goalsError } = useCompanyGoals(apiBase, companyId);
  const { data: selfImprove } = useSelfImprovementSummary(apiBase, companyId);
  const { data: proposals = [], isLoading: proposalsLoading, error: proposalsError } =
    useSelfImprovementProposals(apiBase, companyId);
  const { data: promotions = [], isLoading: promotionsLoading } =
    useStorePromotions(apiBase, companyId);
  const { data: artifacts = [], isLoading: artifactsLoading } =
    useMemoryArtifacts(apiBase, companyId);

  const [newGoalTitle, setNewGoalTitle] = useState("");
  const [skillDraft, setSkillDraft] = useState({
    skill_id: "",
    title: "",
    principle: "",
    role: "",
    task: "",
  });
  const [beliefDraft, setBeliefDraft] = useState({
    title: "",
    content: "",
    confidence: "0.8",
    tags: "skill",
  });
  const [roodbJsonInput, setRoodbJsonInput] = useState("");
  const [ladybugJsonInput, setLadybugJsonInput] = useState("");
  const [confirmingRollback, setConfirmingRollback] = useState<string | null>(null);
  const [confirmingApply, setConfirmingApply] = useState<string | null>(null);
  const [webIngestUrl, setWebIngestUrl] = useState("");
  const [fileIngestPath, setFileIngestPath] = useState("");
  const [imageIngestText, setImageIngestText] = useState("");
  const [audioIngestText, setAudioIngestText] = useState("");
  const [retrievalDraft, setRetrievalDraft] = useState("");
  const [retrievalApplied, setRetrievalApplied] = useState("");
  const [memoryEntityType, setMemoryEntityType] = useState("");
  const [memoryEntityId, setMemoryEntityId] = useState("");
  const [memoryLatestOnly, setMemoryLatestOnly] = useState(true);
  const [selectedMemoryId, setSelectedMemoryId] = useState<string | null>(null);

  const invalidateIntel = () => {
    void qc.invalidateQueries({ queryKey: ["hsm", "intelligence", apiBase, companyId] });
    void qc.invalidateQueries({ queryKey: ["hsm", "goals", apiBase, companyId] });
  };
  const invalidateMemory = () => {
    void qc.invalidateQueries({ queryKey: ["hsm", "memory-artifacts", apiBase, companyId] });
    void qc.invalidateQueries({ queryKey: ["hsm", "memory-inspect", apiBase, companyId] });
    void qc.invalidateQueries({ queryKey: ["hsm", "memory-metrics", apiBase, companyId] });
  };

  const { data: memoryInspect } = useMemoryInspect(apiBase, companyId, selectedMemoryId);
  const retrievalDebug = useQuery({
    queryKey: [
      "hsm",
      "memory-retrieval-debug",
      apiBase,
      companyId,
      retrievalApplied,
      memoryEntityType,
      memoryEntityId,
      memoryLatestOnly,
    ],
    queryFn: async () => {
      const qs = new URLSearchParams();
      qs.set("q", retrievalApplied);
      qs.set("scope", "shared");
      if (memoryLatestOnly) qs.set("latest_only", "true");
      if (memoryEntityType.trim()) qs.set("entity_type", memoryEntityType.trim());
      if (memoryEntityId.trim()) qs.set("entity_id", memoryEntityId.trim());
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/memory/retrieval-debug?${qs.toString()}`,
      );
      const j: MemoryRetrievalResponse = await r.json().catch(() => ({}));
      if (!r.ok) throw new Error(j.error ?? `${r.status}`);
      return j;
    },
    enabled: !!companyId && retrievalApplied.trim().length > 0,
  });
  const memoryMetrics = useQuery({
    queryKey: ["hsm", "memory-metrics", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/memory/metrics`);
      const j: MemoryMetricsResponse = await r.json().catch(() => ({}));
      if (!r.ok) throw new Error(j.error ?? `${r.status}`);
      return j;
    },
    enabled: !!companyId,
    refetchInterval: 15_000,
  });

  const createGoal = useIntelligenceGoalMutation({
    apiBase,
    companyId,
    onSuccess: () => { setNewGoalTitle(""); invalidateIntel(); },
  });
  const { generateProposals, runWeeklyNudge, replayProposal, applyProposal } =
    useIntelligenceImprovementMutations({
      apiBase,
      companyId,
      onSuccess: () => {
        void qc.invalidateQueries({ queryKey: ["hsm", "self-improvement-proposals", apiBase, companyId] });
        void qc.invalidateQueries({ queryKey: ["hsm", "self-improvement", apiBase, companyId] });
        void qc.invalidateQueries({ queryKey: ["hsm", "intelligence", apiBase, companyId] });
      },
    });
  const { promoteRoodb, importLadybug, rollbackPromotion } =
    useIntelligencePromotionMutations({
      apiBase,
      companyId,
      onPromoteSuccess: () => {
        setSkillDraft({ skill_id: "", title: "", principle: "", role: "", task: "" });
        setRoodbJsonInput("");
        void qc.invalidateQueries({ queryKey: ["hsm", "store-promotions", apiBase, companyId] });
      },
      onImportSuccess: () => {
        setBeliefDraft({ title: "", content: "", confidence: "0.8", tags: "skill" });
        setLadybugJsonInput("");
        void qc.invalidateQueries({ queryKey: ["hsm", "store-promotions", apiBase, companyId] });
      },
      onRollbackSuccess: () => {
        void qc.invalidateQueries({ queryKey: ["hsm", "store-promotions", apiBase, companyId] });
      },
    });
  const { ingestMemory, retryArtifact, updateMemory } = useIntelligenceMemoryMutations({
    apiBase,
    companyId,
    onIngestSuccess: () => {
      setWebIngestUrl("");
      setFileIngestPath("");
      setImageIngestText("");
      setAudioIngestText("");
      invalidateMemory();
    },
    onRetrySuccess: invalidateMemory,
    onUpdateSuccess: () => {
      invalidateMemory();
      void qc.invalidateQueries({ queryKey: ["hsm", "memory-retrieval-debug", apiBase, companyId] });
    },
  });
  const stats = intel
    ? [
        { label: "Goals (active)", value: intel.goals.active },
        { label: "Goals (total)", value: intel.goals.total },
        { label: "Tasks open", value: intel.tasks.open },
        { label: "In progress", value: intel.tasks.in_progress },
        { label: "Done / closed", value: intel.tasks.done_or_closed },
        { label: "Needs human", value: intel.tasks.requires_human_open },
        { label: "Checked out now", value: intel.tasks.checked_out_now },
        { label: "Agents", value: intel.workforce.agents_non_terminated },
        { label: "Spend (total)", value: formatUsd(intel.spend.total_usd) },
      ]
    : [];

  const parsedSkillBulk = tryParseArray(roodbJsonInput);
  const parsedBeliefBulk = tryParseArray(ladybugJsonInput);
  const skillDraftReady =
    skillDraft.skill_id.trim() && skillDraft.title.trim() && skillDraft.principle.trim();
  const beliefDraftReady = beliefDraft.content.trim();

  if (!companyId) {
    return (
      <div className="space-y-4">
        <p className="pc-page-eyebrow">Runtime</p>
        <h1 className="pc-page-title">Intelligence</h1>
        <p className="pc-page-desc">
          Select a company to see goals, tasks, signals, and coordination health.
        </p>
      </div>
    );
  }

  return (
    <div className="space-y-5">
      <div>
        <p className="pc-page-eyebrow">Runtime</p>
        <h1 className="pc-page-title">Intelligence{companyLabel ? ` — ${companyLabel}` : ""}</h1>
        <p className="pc-page-desc">
          Company health, improvement proposals, skills, and memory in one place.
        </p>
      </div>

      {intelError ? (
        <p className="text-xs text-destructive">
          {intelError instanceof Error ? intelError.message : "Failed to load intelligence summary"}
        </p>
      ) : null}

      {/* ── KPI strip ─────────────────────────────────────────── */}
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
        {intelLoading
          ? Array.from({ length: 9 }).map((_, i) => <Skeleton key={i} className="h-16 rounded-lg" />)
          : stats.map((s) => (
              <Card key={s.label} className="pc-panel border-admin-border">
                <CardContent className="px-3 py-3">
                  <p className="font-mono text-xl tabular-nums text-foreground">{s.value}</p>
                  <p className="mt-0.5 text-[11px] text-muted-foreground">{s.label}</p>
                </CardContent>
              </Card>
            ))}
      </div>

      <AttentionsDreamsPanel />

      {/* ── Tabbed sections ───────────────────────────────────── */}
      <Tabs defaultValue="self-improvement" className="w-full">
        <TabsList className="border-admin-border">
          <TabsTrigger value="self-improvement" className="text-xs">Improvements</TabsTrigger>
          <TabsTrigger value="promote" className="text-xs">Skills</TabsTrigger>
          <TabsTrigger value="memory" className="text-xs">Memory</TabsTrigger>
          <TabsTrigger value="db-cxo" className="text-xs">DB → CXO</TabsTrigger>
          <TabsTrigger value="signals" className="text-xs">Activity</TabsTrigger>
          <TabsTrigger value="goals" className="text-xs">Goals</TabsTrigger>
        </TabsList>

        {/* ── Tab: Self-improvement ───────────────────────────── */}
        <IntelligenceSelfImprovementTab
          summary={selfImprove}
          proposals={proposals}
          proposalsLoading={proposalsLoading}
          proposalsError={proposalsError instanceof Error ? proposalsError.message : proposalsError ? "Failed to load proposals" : null}
          generating={generateProposals.isPending}
          nudging={runWeeklyNudge.isPending}
          replaying={replayProposal.isPending}
          applying={applyProposal.isPending}
          confirmingApply={confirmingApply}
          onGenerate={() => generateProposals.mutate()}
          onNudge={() => runWeeklyNudge.mutate()}
          onReplay={(id) => replayProposal.mutate(id)}
          onRequestApply={setConfirmingApply}
          onApply={(id) => { applyProposal.mutate(id); setConfirmingApply(null); }}
        />

        {/* ── Tab: Promote skills ─────────────────────────────── */}
        <IntelligencePromoteTab
          skillDraft={skillDraft}
          setSkillDraft={setSkillDraft}
          beliefDraft={beliefDraft}
          setBeliefDraft={setBeliefDraft}
          roodbJsonInput={roodbJsonInput}
          setRoodbJsonInput={setRoodbJsonInput}
          ladybugJsonInput={ladybugJsonInput}
          setLadybugJsonInput={setLadybugJsonInput}
          parsedSkillBulk={parsedSkillBulk}
          parsedBeliefBulk={parsedBeliefBulk}
          skillDraftReady={skillDraftReady}
          beliefDraftReady={beliefDraftReady}
          promoteRoodb={promoteRoodb}
          importLadybug={importLadybug}
          rollbackPromotion={rollbackPromotion}
          promotions={promotions}
          promotionsLoading={promotionsLoading}
          confirmingRollback={confirmingRollback}
          setConfirmingRollback={setConfirmingRollback}
        />

        {/* ── Tab: Memory engine ──────────────────────────────── */}
        <IntelligenceMemoryTab
          memoryMetrics={memoryMetrics}
          webIngestUrl={webIngestUrl}
          setWebIngestUrl={setWebIngestUrl}
          fileIngestPath={fileIngestPath}
          setFileIngestPath={setFileIngestPath}
          imageIngestText={imageIngestText}
          setImageIngestText={setImageIngestText}
          audioIngestText={audioIngestText}
          setAudioIngestText={setAudioIngestText}
          ingestMemory={ingestMemory}
          updateMemory={updateMemory}
          artifacts={artifacts}
          artifactsLoading={artifactsLoading}
          retryArtifact={retryArtifact}
          retrievalDraft={retrievalDraft}
          setRetrievalDraft={setRetrievalDraft}
          setRetrievalApplied={setRetrievalApplied}
          memoryEntityType={memoryEntityType}
          setMemoryEntityType={setMemoryEntityType}
          memoryEntityId={memoryEntityId}
          setMemoryEntityId={setMemoryEntityId}
          memoryLatestOnly={memoryLatestOnly}
          setMemoryLatestOnly={setMemoryLatestOnly}
          retrievalDebug={retrievalDebug}
          selectedMemoryId={selectedMemoryId}
          setSelectedMemoryId={setSelectedMemoryId}
          memoryInspect={memoryInspect}
        />

        {/* ── Tab: DB → CXO ───────────────────────────────────── */}
        <IntelligenceDbCxoTab apiBase={apiBase} companyId={companyId} />

        {/* ── Tab: Signals & feed ─────────────────────────────── */}
        <IntelligenceActivityTab
          apiBase={apiBase}
          companyId={companyId}
          intelligence={intel}
          loading={intelLoading}
        />

        {/* ── Tab: Goals ──────────────────────────────────────── */}
        <IntelligenceGoalsTab
          apiBase={apiBase}
          companyId={companyId}
          goals={goals}
          loading={goalsLoading}
          error={goalsError instanceof Error ? goalsError.message : goalsError ? "Failed to load goals" : null}
          newGoalTitle={newGoalTitle}
          creating={createGoal.isPending}
          onTitleChange={setNewGoalTitle}
          onCreate={() => createGoal.mutate(newGoalTitle.trim())}
          onRefresh={invalidateIntel}
        />
      </Tabs>
    </div>
  );
}
