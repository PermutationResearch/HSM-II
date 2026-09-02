import { Badge } from "@/app/components/ui/badge";
import Link from "next/link";
import {
  decisionCardView,
  type RunStoryDecisionCard,
  type RunStoryWindow,
} from "@/app/lib/run-story";

function label(value: string): string {
  return value.replaceAll("_", " ");
}

function probabilityLabel(value: number | null): string {
  return value == null ? "Unavailable" : `${(value * 100).toFixed(1)}%`;
}

export function RunStoryDecisionCards({
  decisions,
  window,
}: {
  decisions: RunStoryDecisionCard[];
  window: RunStoryWindow | undefined;
}) {
  if (decisions.length === 0) return null;

  return (
    <section aria-labelledby="run-story-decisions-title" className="border-t border-admin-border pt-3">
      <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
        <h2 id="run-story-decisions-title" className="text-sm font-medium text-foreground">
          Decision evidence
        </h2>
        {window?.truncated ? (
          <p className="font-mono text-[10px] text-amber-200">
            Showing {window.returned} of {window.total} decisions
          </p>
        ) : null}
      </div>
      <div className="grid gap-3 lg:grid-cols-2">
        {decisions.map((card) => {
          const view = decisionCardView(card);
          return (
            <article key={card.id} className="rounded border border-admin-border/80 bg-background/40 p-3">
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div>
                  <p className="font-mono text-[10px] uppercase tracking-wide text-muted-foreground">
                    {label(card.family)}
                  </p>
                  <p className="mt-1 text-sm text-foreground">
                    {label(card.chosen_action)}
                    {view.changedByGate ? ` → ${label(card.effective_action)}` : null}
                  </p>
                </div>
                <div className="flex flex-wrap justify-end gap-1">
                  <Badge variant={card.status.state === "invalid" ? "destructive" : "outline"} className="font-mono text-[9px]">
                    {label(card.status.state)}
                  </Badge>
                  {view.changedByGate ? <Badge variant="secondary" className="font-mono text-[9px]">fallback</Badge> : null}
                </div>
              </div>

              <dl className="mt-3 grid grid-cols-2 gap-2 text-xs">
                <div>
                  <dt className="text-muted-foreground">Labeled probability</dt>
                  <dd className="font-mono text-foreground">{probabilityLabel(view.probability)}</dd>
                </div>
                <div>
                  <dt className="text-muted-foreground">Policy</dt>
                  <dd className="truncate font-mono text-foreground" title={card.evidence?.policy_digest}>
                    {card.evidence?.policy_digest?.slice(0, 18) ?? "unavailable"}
                  </dd>
                </div>
              </dl>
              <p className="mt-2 text-[11px] text-amber-100">
                Prediction is currently uncalibrated. This is a route-label probability, not success probability.{" "}
                <Link className="underline underline-offset-2" href="/workspace/quality/decision-calibration">
                  Inspect calibration
                </Link>
              </p>

              <details className="mt-3 border-t border-admin-border/70 pt-2">
                <summary className="cursor-pointer text-xs text-foreground">Why this route?</summary>
                <div className="mt-2 space-y-2 text-xs text-muted-foreground">
                  <p>Status: {label(card.status.reason_code)}</p>
                  {view.fallbackReasons.length > 0 ? (
                    <p>Gate reasons: {view.fallbackReasons.map(label).join(", ")}</p>
                  ) : null}
                  {card.evidence?.candidates.map((candidate) => (
                    <div key={candidate.action} className="border-l border-admin-border pl-2">
                      <p className="text-foreground">
                        {label(candidate.action)} · {probabilityLabel(candidate.probability ?? null)}
                      </p>
                      {[...candidate.factors]
                        .sort((left, right) => Math.abs(right.contribution) - Math.abs(left.contribution))
                        .slice(0, 4)
                        .map((factor) => (
                        <p key={factor.name} className="font-mono text-[10px]">
                          {label(factor.name)}: {factor.contribution >= 0 ? "+" : ""}{factor.contribution.toFixed(3)}
                        </p>
                        ))}
                    </div>
                  ))}
                </div>
              </details>

              <details className="mt-2">
                <summary className="cursor-pointer text-xs text-muted-foreground">Inspect evidence JSON</summary>
                <pre className="mt-2 max-h-80 overflow-auto whitespace-pre-wrap break-all rounded bg-black/20 p-2 font-mono text-[9px] text-muted-foreground">
                  {JSON.stringify(card, null, 2)}
                </pre>
              </details>
            </article>
          );
        })}
      </div>
    </section>
  );
}
