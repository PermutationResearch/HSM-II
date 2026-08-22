import { Badge } from "@/app/components/ui/badge";
import type { OperatorVocabulary } from "@/app/lib/run-story";

export function RunStoryOperatorVocabulary({
  vocabulary,
  loading = false,
  error,
}: {
  vocabulary: OperatorVocabulary | null;
  loading?: boolean;
  error?: unknown;
}) {
  return (
    <section aria-labelledby="run-story-operator-vocabulary-title" className="rounded border border-admin-border/70 bg-background/40">
      <details>
        <summary className="flex cursor-pointer list-none items-center justify-between gap-3 px-3 py-2 text-xs font-medium text-foreground focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2">
          <span id="run-story-operator-vocabulary-title">Operator vocabulary</span>
          <Badge variant="outline" className="font-mono text-[9px]">
            {loading ? "loading" : vocabulary ? `${vocabulary.verbs.length} verbs` : "unavailable"}
          </Badge>
        </summary>
        <div className="border-t border-admin-border/60 px-3 py-3">
          {loading ? <p className="text-xs text-muted-foreground">Reading the server-authored contract…</p> : null}
          {!loading && error ? (
            <p role="status" className="text-xs text-muted-foreground">
              Operator vocabulary is unavailable; run-story actions remain governed by the server projection.
            </p>
          ) : null}
          {!loading && !error && vocabulary ? (
            <ul className="grid gap-2 sm:grid-cols-2" aria-label="Server-authored operator verbs">
              {vocabulary.verbs.map((contract) => (
                <li key={contract.verb} className="rounded border border-admin-border/60 px-2 py-2">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="font-mono text-[10px] text-foreground">{contract.verb}</span>
                    <Badge variant="secondary" className="font-mono text-[9px]">{contract.disposition}</Badge>
                  </div>
                  <p className="mt-1 text-[10px] leading-4 text-muted-foreground">{contract.reason}</p>
                  <p className="mt-1 font-mono text-[9px] text-muted-foreground">
                    authority={contract.authority} · evidence={contract.evidence}
                  </p>
                </li>
              ))}
            </ul>
          ) : null}
        </div>
      </details>
    </section>
  );
}
