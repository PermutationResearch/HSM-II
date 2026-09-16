import type { HsmDecisionStory } from "@/app/lib/hsm-api-types";

export type RecurringOverrideOccurrence = {
  episodeId: string;
  decisionKey: string;
  question: string;
  openedAt: string;
  recommendedOption: string;
  selectedOption: string;
  reason: string;
  hasMatureOutcomeEvidence: boolean;
};

export type RecurringOverridePattern = {
  id: string;
  decisionKey: string;
  recommendedOption: string;
  selectedOption: string;
  occurrences: RecurringOverrideOccurrence[];
  matureOutcomeEpisodeCount: number;
};

const enactedModes = new Set(["human", "hybrid"]);

function humanize(value: string): string {
  return value
    .replace(/[_-]+/g, " ")
    .replace(/\b\w/g, (letter) => letter.toUpperCase());
}

function labelFor(story: HsmDecisionStory, optionKey: string): string {
  return story.open.alternatives.find((option) => option.key === optionKey)?.label ?? optionKey;
}

function usefulText(value: string): string | null {
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function reasonFor(intervention: HsmDecisionStory["interventions"][number]): string {
  const missingContext = intervention.missing_context
    .map((item) => usefulText(item.detail))
    .find((detail): detail is string => detail !== null);
  if (missingContext) return missingContext;
  const reasonCodes = intervention.reason_codes.map(humanize).filter(Boolean);
  if (reasonCodes.length > 0) return reasonCodes.join(" · ");
  return usefulText(intervention.rationale) ?? "No reason was recorded.";
}

/**
 * Finds repeated, enacted human overrides. It deliberately does not evaluate
 * whether an outcome was good, infer a policy change, or promote anything.
 */
export function buildRecurringOverridePatterns(stories: HsmDecisionStory[]): RecurringOverridePattern[] {
  const groups = new Map<string, RecurringOverridePattern>();

  for (const story of stories) {
    const resolution = story.resolution;
    if (!resolution || !enactedModes.has(resolution.mode)) continue;
    const selectedOverrides = story.interventions.filter(
      (intervention) => intervention.kind === "override" &&
        intervention.selected_option_key !== null &&
        intervention.selected_option_key === resolution.option_key,
    );
    const override = selectedOverrides.at(-1);
    if (!override?.selected_option_key) continue;

    const recommendation = story.recommendations
      .slice()
      .reverse()
      .find((item) => item.option_key !== override.selected_option_key);
    if (!recommendation) continue;

    const key = JSON.stringify([story.decision_key, recommendation.option_key, override.selected_option_key]);
    const occurrence: RecurringOverrideOccurrence = {
      episodeId: story.open.episode_id,
      decisionKey: story.decision_key,
      question: story.open.question,
      openedAt: story.open.opened_at,
      recommendedOption: labelFor(story, recommendation.option_key),
      selectedOption: labelFor(story, override.selected_option_key),
      reason: reasonFor(override),
      hasMatureOutcomeEvidence: story.outcomes.some((outcome) => outcome.status === "mature"),
    };
    const existing = groups.get(key);
    if (existing) {
      // A decision can have several intervention events, but it counts once.
      if (!existing.occurrences.some((item) => item.episodeId === occurrence.episodeId)) {
        existing.occurrences.push(occurrence);
      }
      continue;
    }
    groups.set(key, {
      id: key,
      decisionKey: story.decision_key,
      recommendedOption: occurrence.recommendedOption,
      selectedOption: occurrence.selectedOption,
      occurrences: [occurrence],
      matureOutcomeEpisodeCount: 0,
    });
  }

  return [...groups.values()]
    .map((pattern) => ({
      ...pattern,
      occurrences: pattern.occurrences.sort((left, right) => right.openedAt.localeCompare(left.openedAt)),
      matureOutcomeEpisodeCount: pattern.occurrences.filter((item) => item.hasMatureOutcomeEvidence).length,
    }))
    .filter((pattern) => new Set(pattern.occurrences.map((item) => item.episodeId)).size >= 2)
    .sort((left, right) => right.occurrences.length - left.occurrences.length);
}

export function outcomeEvidenceLabel(pattern: RecurringOverridePattern): string {
  const count = pattern.matureOutcomeEpisodeCount;
  const total = pattern.occurrences.length;
  if (count === 0) return "Outcome evidence is still pending.";
  return `Mature outcome evidence is attached to ${count} of ${total} decisions.`;
}
