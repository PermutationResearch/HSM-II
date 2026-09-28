export function frameForSelection<T extends { id: string }>(
  story: { frames: T[] },
  selectedFrameId: string | null,
): T | null {
  if (selectedFrameId) {
    const selected = story.frames.find((frame) => frame.id === selectedFrameId);
    if (selected) return selected;
  }
  return story.frames[0] ?? null;
}

export function evidenceLabel(ref: {
  kind: string;
  id: string;
  event_seq?: number;
}): string {
  const suffix = ref.event_seq == null ? ref.id : `${ref.id} · seq ${ref.event_seq}`;
  return `${ref.kind.replaceAll("_", " ")} · ${suffix}`;
}

type EvidenceRow = { id?: string; event_id?: string };

export function resolveStoryEvidence(
  story: {
    run: { id: string; task: unknown };
    events: EvidenceRow[];
    frames: EvidenceRow[];
    decisions: EvidenceRow[];
    receipts: {
      terminal_run_receipts: EvidenceRow[];
      quality_verdict: EvidenceRow | null;
      bead_correlations: EvidenceRow[];
    };
  },
  ref: { kind: string; id: string },
): unknown | null {
  if (ref.kind === "agent_run" && story.run.id === ref.id) return story.run;
  if (ref.kind === "task" && story.run.task && typeof story.run.task === "object"
    && "id" in story.run.task && story.run.task.id === ref.id) return story.run.task;
  const rows = ref.kind === "task_terminal_event" ? story.receipts.terminal_run_receipts
    : ref.kind === "outcome_quality_verdict" ? story.receipts.quality_verdict ? [story.receipts.quality_verdict] : []
      : ref.kind === "workflow_frame" ? story.frames
        : ref.kind === "bead_correlation" ? story.receipts.bead_correlations
          : ref.kind === "trace_router_decision" ? story.decisions
            : ref.kind === "run_event" ? story.events : [];
  return rows.find((row) => row.id === ref.id || row.event_id === ref.id) ?? null;
}

export function partialStoryWindows(
  windows: Record<string, { truncated: boolean; returned: number; authoritative_total?: number; total: number }>,
): Array<{ section: string; returned: number; total: number }> {
  return Object.entries(windows)
    .filter(([, window]) => window.truncated)
    .map(([section, window]) => ({ section, returned: window.returned, total: window.authoritative_total ?? window.total }))
    .sort((a, b) => a.section.localeCompare(b.section));
}

export type DecisionCardView = {
  probability: number | null;
  changedByGate: boolean;
  fallbackReasons: string[];
};

export function decisionCardView(card: {
  status: { state: string };
  chosen_action: string;
  effective_action: string;
  evidence: {
    candidates?: Array<{ action: string; probability?: number }>;
    fallback?: { reason_codes?: string[] };
  } | null;
}): DecisionCardView {
  const selected = card.status.state === "available"
    ? card.evidence?.candidates?.find((candidate) => candidate.action === card.chosen_action)
    : undefined;
  // A probability is only shown when it is a real unit-interval number; an
  // absent or out-of-range value renders as "no probability", never as 0.
  const candidateProbability = selected?.probability;
  const probability = candidateProbability !== undefined
    && Number.isFinite(candidateProbability)
    && candidateProbability >= 0
    && candidateProbability <= 1
    ? candidateProbability
    : null;
  const fallbackReasons = Array.isArray(card.evidence?.fallback?.reason_codes)
    ? card.evidence.fallback.reason_codes.filter((reason): reason is string => typeof reason === "string")
    : [];
  return {
    probability,
    changedByGate: card.chosen_action !== card.effective_action,
    fallbackReasons,
  };
}
