"use client";

import { AlertTriangle, ArrowUpRight, Eye, FileWarning, ShieldCheck } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import type { ReadingDiffPacket } from "./workspace-diff-review-model";

type ReadingDiffPanelProps = {
  packet: ReadingDiffPacket;
  sensitivePaths: string[];
  onOpenFull: (physicalLine?: number) => void;
};

export function ReadingDiffPanel({ packet, sensitivePaths, onOpenFull }: ReadingDiffPanelProps) {
  if (!packet.proof_fresh || packet.outcome.outcome === "full_diff_fallback") {
    const refusal = packet.outcome.outcome === "full_diff_fallback"
      ? packet.outcome.refusal
      : "Reading Diff proof is stale.";
    return (
      <section className="space-y-4 border border-amber-500/40 bg-amber-500/10 p-5" aria-labelledby="reading-fallback-heading">
        <div className="flex items-start gap-3">
          <AlertTriangle className="mt-0.5 size-4 shrink-0 text-amber-500" />
          <div><h2 id="reading-fallback-heading" className="text-sm font-semibold">Reading Diff unavailable—safe fallback active</h2><p className="mt-1 text-sm text-muted-foreground">{refusal}</p></div>
        </div>
        <p className="text-xs text-muted-foreground">No partial model output was rendered. The immutable Full Diff remains authoritative.</p>
        <Button type="button" className="gap-2" onClick={() => onOpenFull()}><Eye className="size-4" />Open Full Diff</Button>
      </section>
    );
  }

  const reading = packet.outcome.projection;
  const mappedOmissions = reading.coordinate_map.filter((coordinate) => coordinate.kind === "omission_marker" || coordinate.kind === "elision_projection");
  return (
    <section className="space-y-4" aria-labelledby="reading-heading">
      <div className="grid gap-3 border border-admin-border bg-card p-4 lg:grid-cols-[minmax(0,1fr)_auto]">
        <div>
          <div className="flex flex-wrap items-center gap-2"><ShieldCheck className="size-4 text-primary" /><h2 id="reading-heading" className="text-base font-semibold">Reading Diff</h2><Badge variant="outline">non-applicable</Badge><Badge variant="outline">advisory</Badge></div>
          <p className="mt-2 text-sm text-muted-foreground">{reading.summary}</p>
          <div className="mt-3 flex flex-wrap gap-2 text-xs">
            <Badge variant="outline">{reading.retention.retained_changed_rows}/{reading.retention.original_changed_rows} changed rows retained</Badge>
            <Badge variant="outline">{Math.round(reading.retention.retained_changed_ratio * 100)}% retention</Badge>
            <Badge variant="outline">{reading.retention.represented_hunks}/{reading.retention.original_hunks} hunks represented</Badge>
            <Badge variant="outline">{packet.output_tokens} output tokens · {packet.latency_ms}ms</Badge>
          </div>
        </div>
        <Button type="button" variant="outline" className="gap-2 self-start" onClick={() => onOpenFull()}><Eye className="size-4" />Open authoritative Full Diff</Button>
      </div>

      {sensitivePaths.length ? (
        <div className="border border-rose-500/30 bg-rose-500/5 p-3">
          <div className="flex items-center gap-2 text-xs font-semibold"><FileWarning className="size-4 text-rose-500" />Sensitive paths changed</div>
          <div className="mt-2 flex flex-wrap gap-2">{sensitivePaths.map((path) => <Badge key={path} variant="outline" className="font-mono">{path}</Badge>)}</div>
          <p className="mt-2 text-xs text-muted-foreground">{reading.sensitive_compression_used ? "Explicit company policy permitted compression; inspect Full Diff." : "Compiler policy retained sensitive hunks in full."}</p>
        </div>
      ) : null}

      <div className="overflow-hidden border border-admin-border bg-card">
        <div className="border-b border-admin-border px-3 py-2 text-xs text-muted-foreground">Compiler-rendered inert text. It cannot be applied as a patch.</div>
        <pre className="max-h-[620px] overflow-auto whitespace-pre p-4 font-mono text-xs leading-5 motion-reduce:scroll-auto" tabIndex={0} aria-label="Non-applicable Reading Diff output">{reading.output}</pre>
      </div>

      {mappedOmissions.length ? (
        <nav aria-label="Reading Diff coordinate map" className="space-y-2 border border-admin-border bg-card p-4">
          <h3 className="text-sm font-semibold">Inspect omitted source in Full Diff</h3>
          <div className="flex flex-wrap gap-2">
            {mappedOmissions.map((coordinate) => (
              <Button key={coordinate.output_line} type="button" size="sm" variant="outline" className="gap-2" onClick={() => onOpenFull(coordinate.original_start_line ?? undefined)}>
                <ArrowUpRight className="size-3" />Reading line {coordinate.output_line} → source {coordinate.original_start_line}{coordinate.original_end_line !== coordinate.original_start_line ? `–${coordinate.original_end_line}` : ""}
              </Button>
            ))}
          </div>
        </nav>
      ) : null}
      <p className="text-xs text-muted-foreground">Gateway receipt: {packet.gateway_receipt.ledger} · provider terminal: {String(packet.gateway_receipt.provider_finished)} · Full Diff authoritative.</p>
    </section>
  );
}
