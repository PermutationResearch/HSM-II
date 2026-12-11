import { useQuery } from "@tanstack/react-query";
import { companyOsUrl } from "./company-api-url";
import { getErrorMessage, readJsonObject } from "./hsm-query-utils";
import type {
  HsmDecisionEpisodeListItem,
  HsmDecisionIntervention,
  HsmDecisionMissingContext,
  HsmDecisionOption,
  HsmDecisionOutcome,
  HsmDecisionRecommendation,
  HsmDecisionResolution,
  HsmDecisionStory,
} from "./hsm-api-types";
import { isStringValue, type JsonObject, type JsonValue } from "./json-value";
import { asObject } from "./runtime-contract";

type DecisionBoundaryValue =
  | JsonValue
  | HsmDecisionEpisodeListItem
  | HsmDecisionIntervention
  | HsmDecisionMissingContext
  | HsmDecisionOption
  | HsmDecisionOutcome
  | HsmDecisionRecommendation
  | HsmDecisionResolution
  | HsmDecisionStory;

function hasStrings(object: JsonObject, fields: readonly string[]): boolean {
  return fields.every((field) => isStringValue(object[field]));
}

function isDecisionEpisodeListItem(
  value: DecisionBoundaryValue,
): value is HsmDecisionEpisodeListItem {
  const object = asObject(value);
  return (
    object !== null &&
    hasStrings(object, ["episode_id", "decision_key", "dri_ref", "opened_at", "outcome_horizon_at"])
  );
}

function isDecisionOption(value: DecisionBoundaryValue): value is HsmDecisionOption {
  const object = asObject(value);
  return object !== null && hasStrings(object, ["key", "label"]);
}

function isDecisionRecommendation(
  value: DecisionBoundaryValue,
): value is HsmDecisionRecommendation {
  const object = asObject(value);
  if (object === null || !hasStrings(object, ["option_key", "rationale"])) return false;
  if (object.model_provenance === undefined) return true;
  const provenance = asObject(object.model_provenance);
  return (
    provenance !== null &&
    hasStrings(provenance, [
      "provider",
      "requested_model",
      "provider_thread_id",
      "inference_receipt_id",
      "input_digest",
      "output_digest",
    ]) &&
    (provenance.reported_model === null || isStringValue(provenance.reported_model)) &&
    (provenance.checkpoint === null || isStringValue(provenance.checkpoint))
  );
}

function isDecisionMissingContext(
  value: DecisionBoundaryValue,
): value is HsmDecisionMissingContext {
  const object = asObject(value);
  return object !== null && hasStrings(object, ["key", "detail"]);
}

function isDecisionIntervention(value: DecisionBoundaryValue): value is HsmDecisionIntervention {
  const object = asObject(value);
  return (
    object !== null &&
    hasStrings(object, ["kind", "actor_ref", "rationale"]) &&
    (object.selected_option_key === null || isStringValue(object.selected_option_key)) &&
    Array.isArray(object.reason_codes) &&
    object.reason_codes.every(isStringValue) &&
    Array.isArray(object.missing_context) &&
    object.missing_context.every(isDecisionMissingContext)
  );
}

function isDecisionResolution(value: DecisionBoundaryValue): value is HsmDecisionResolution {
  const object = asObject(value);
  return object !== null && hasStrings(object, ["option_key", "mode"]);
}

function isDecisionOutcome(value: DecisionBoundaryValue): value is HsmDecisionOutcome {
  const object = asObject(value);
  return object !== null && hasStrings(object, ["status", "summary"]);
}

function isDecisionStory(value: DecisionBoundaryValue): value is HsmDecisionStory {
  const object = asObject(value);
  const open = object ? asObject(object.open) : null;
  if (
    object === null ||
    open === null ||
    !hasStrings(object, ["schema", "decision_key"]) ||
    !hasStrings(open, ["episode_id", "question", "opened_at"]) ||
    (open.task_id !== undefined && open.task_id !== null && !isStringValue(open.task_id)) ||
    !Array.isArray(open.alternatives) ||
    !open.alternatives.every(isDecisionOption) ||
    !Array.isArray(object.recommendations) ||
    !object.recommendations.every(isDecisionRecommendation) ||
    !Array.isArray(object.interventions) ||
    !object.interventions.every(isDecisionIntervention) ||
    !Array.isArray(object.outcomes) ||
    !object.outcomes.every(isDecisionOutcome)
  ) {
    return false;
  }
  return object.resolution === null || isDecisionResolution(object.resolution);
}

function parseArray<T extends DecisionBoundaryValue>(
  value: JsonValue,
  guard: (candidate: DecisionBoundaryValue) => candidate is T,
): T[] {
  if (!Array.isArray(value)) return [];
  return value.filter((candidate): candidate is T => guard(candidate));
}

function requireStory(value: JsonValue): HsmDecisionStory {
  if (!isDecisionStory(value)) throw new Error("invalid decision story response");
  return value;
}

/**
 * Read the decision index and its story evidence. It deliberately has no
 * mutation path: recurring overrides are review signals, not policy changes.
 */
export function companyDecisionStoriesKey(
  apiBase: string,
  companyId: string | null,
  taskId?: string,
) {
  const companyKey = ["hsm", "decision-stories", apiBase, companyId];
  return taskId ? [...companyKey, taskId] : companyKey;
}

export function useCompanyDecisionStories(
  apiBase: string,
  companyId: string | null,
  taskId?: string,
) {
  return useQuery({
    queryKey: companyDecisionStoriesKey(apiBase, companyId, taskId),
    queryFn: async (): Promise<HsmDecisionStory[]> => {
      if (!companyId) throw new Error("missing company");
      const query = taskId ? `?${new URLSearchParams({ task_id: taskId })}` : "";
      const episodesResponse = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/decision-episodes${query}`),
      );
      const episodesBody = await readJsonObject(episodesResponse);
      if (!episodesResponse.ok) {
        throw new Error(
          getErrorMessage(episodesBody, `decision episodes ${episodesResponse.status}`),
        );
      }
      const episodes = parseArray(episodesBody.episodes, isDecisionEpisodeListItem);
      return Promise.all(
        episodes.map(async ({ episode_id: episodeId }) => {
          const storyResponse = await fetch(
            companyOsUrl(
              apiBase,
              `/api/company/companies/${companyId}/decision-episodes/${encodeURIComponent(episodeId)}/story`,
            ),
          );
          const storyBody = await readJsonObject(storyResponse);
          if (!storyResponse.ok) {
            throw new Error(getErrorMessage(storyBody, `decision story ${storyResponse.status}`));
          }
          const story = requireStory(storyBody.story);
          if (story.open.episode_id !== episodeId || (taskId && story.open.task_id !== taskId)) {
            throw new Error("Decision story does not match the requested episode or task.");
          }
          return story;
        }),
      );
    },
    enabled: !!companyId,
    retry: false,
  });
}
