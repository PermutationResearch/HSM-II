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
