import { Badge } from "@/app/components/ui/badge";
import { RunGanttChart } from "@/app/components/console/RunTimelineChart";
import type { RunStoryEvent, RunStoryWindow } from "@/app/lib/run-story";

export function RunStoryEvidenceRail({
  events,
  window,
  selectedFrameId,
  onSelectFrame,
}: {
  events: RunStoryEvent[];
  window: RunStoryWindow | undefined;
  selectedFrameId: string | null;
  onSelectFrame: (frameId: string) => void;
}) {
  return (
    <section aria-labelledby="run-story-rail-title" className="min-w-0">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <h2 id="run-story-rail-title" className="text-sm font-medium text-foreground">
          Evidence rail
        </h2>
        <Badge variant={window?.truncated ? "outline" : "secondary"} className="font-mono text-[9px]">
          {window?.returned ?? events.length}/{window?.total ?? events.length} events
        </Badge>
      </div>
      <RunGanttChart
        events={events}
        truncatedAtLimit={window?.truncated ?? false}
        selectedFrameId={selectedFrameId}
        onSelectFrame={onSelectFrame}
      />
    </section>
  );
}
