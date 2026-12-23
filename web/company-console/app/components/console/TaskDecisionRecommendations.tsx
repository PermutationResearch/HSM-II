"use client";

import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import {
  companyDecisionStoriesKey,
  useCompanyDecisionStories,
} from "@/app/lib/decision-episode-queries";
import type { HsmDecisionRecommendation, HsmDecisionStory } from "@/app/lib/hsm-api-types";
import { getErrorMessage, readJsonObject } from "@/app/lib/hsm-query-utils";

export function TaskDecisionRecommendations({ taskId }: { taskId: string }) {
  const { apiBase, companyId, companySelectionPending, companySession } = useWorkspace();
  const authorizedCompanyId =
    !companySelectionPending &&
    companySession?.companyId === companyId &&
    ["owner", "admin"].includes(companySession.role?.toLowerCase() ?? "")
      ? companyId
      : null;
  const stories = useCompanyDecisionStories(apiBase, authorizedCompanyId, taskId);

  if (!authorizedCompanyId) return null;

  return (
    <section aria-label="Decisions" className="my-3 space-y-2">
      <h3 className="text-xs font-semibold text-foreground">Decisions</h3>
      {stories.isPending ? (
        <p role="status" className="text-xs text-muted-foreground">
          Loading decisions…
        </p>
      ) : null}
      {stories.error ? (
        <p role="alert" className="break-words text-xs text-destructive">
          {stories.error.message}
        </p>
      ) : null}
      {stories.data?.length === 0 ? (
        <p className="text-xs text-muted-foreground">No decision episode is linked to this task.</p>
      ) : null}
      {stories.data?.map((story) => (
        <TaskDecisionCard
          key={`${authorizedCompanyId}:${story.open.episode_id}`}
          story={story}
          apiBase={apiBase}
          companyId={authorizedCompanyId}
        />
      ))}
    </section>
  );
}

function TaskDecisionCard({
  story,
  apiBase,
  companyId,
}: {
  story: HsmDecisionStory;
  apiBase: string;
  companyId: string;
}) {
  const queryClient = useQueryClient();
  const recommendation = useMutation({
    mutationFn: async (idempotencyKey: string) => {
      const episodeId = encodeURIComponent(story.open.episode_id);
      const path = `/api/company/companies/${companyId}/decision-episodes/${episodeId}/recommend-with-codex`;
      const response = await fetch(companyOsUrl(apiBase, path), {
        method: "POST",
        headers: { "Idempotency-Key": idempotencyKey },
      });
      if (!response.ok) {
        const body = await readJsonObject(response);
        throw new Error(getErrorMessage(body, `Codex recommendation failed (${response.status})`));
      }
    },
    onSuccess: () =>
      queryClient.invalidateQueries({ queryKey: companyDecisionStoriesKey(apiBase, companyId) }),
    retry: false,
  });
  const latest = story.recommendations.at(-1);
  const previous = story.recommendations.slice(0, -1).reverse();

  return (
    <div className="space-y-2 rounded-lg border border-border bg-card p-3">
      <h4 className="break-words text-xs font-medium text-foreground">{story.open.question}</h4>
      {latest ? <RecommendationDetails recommendation={latest} story={story} /> : null}
      {previous.length > 0 ? (
        <details className="space-y-2 text-xs text-muted-foreground">
          <summary className="cursor-pointer">Previous recommendations ({previous.length})</summary>
          {previous.map((item, index) => (
            <RecommendationDetails
              key={item.model_provenance?.inference_receipt_id ?? index}
              recommendation={item}
              story={story}
            />
          ))}
        </details>
      ) : null}
      {story.resolution ? (
        <p className="text-xs text-muted-foreground">
          Selected {optionLabel(story, story.resolution.option_key)}
        </p>
      ) : (
        <Button
          type="button"
          variant="outline"
          size="xs"
          disabled={recommendation.isPending}
          onClick={() => recommendation.mutate(crypto.randomUUID())}
        >
          {recommendation.isPending ? "Requesting recommendation…" : "Get Codex recommendation"}
        </Button>
      )}
      {recommendation.error ? (
        <p role="alert" className="break-words text-xs text-destructive">
          {recommendation.error.message}
        </p>
      ) : null}
    </div>
  );
}

function optionLabel(story: HsmDecisionStory, key: string) {
  return story.open.alternatives.find((alternative) => alternative.key === key)?.label ?? key;
}

function RecommendationDetails({
  recommendation,
  story,
}: {
  recommendation: HsmDecisionRecommendation;
  story: HsmDecisionStory;
}) {
  const provenance = recommendation.model_provenance;
  return (
    <div className="space-y-1 break-words text-xs text-muted-foreground">
      <p className="font-medium text-foreground">
        Recommended {optionLabel(story, recommendation.option_key)}
      </p>
      <p className="whitespace-pre-wrap">{recommendation.rationale}</p>
      {provenance ? (
        <dl className="[&_dt]:inline [&_dd]:inline [&_dd]:break-all">
          <div>
            <dt>Provider</dt>
            {" · "}
            <dd>{provenance.provider}</dd>
          </div>
          <div>
            <dt>Requested model</dt>
            {" · "}
            <dd>{provenance.requested_model}</dd>
          </div>
          {provenance.reported_model ? (
            <div>
              <dt>Reported model</dt>
              {" · "}
              <dd>{provenance.reported_model}</dd>
            </div>
          ) : null}
          <div>
            <dt>Checkpoint</dt>
            {" · "}
            <dd>{provenance.checkpoint ?? "Unavailable from provider"}</dd>
          </div>
          <div>
            <dt>Inference receipt</dt>
            {" · "}
            <dd>{provenance.inference_receipt_id}</dd>
          </div>
        </dl>
      ) : null}
    </div>
  );
}
