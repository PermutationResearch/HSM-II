import { Badge } from "@/app/components/ui/badge";
import type { RunStoryNode } from "@/app/lib/run-story";

export function RunStoryNodeTree({
  nodes,
  selectedFrameId,
  onSelect,
}: {
  nodes: RunStoryNode[];
  selectedFrameId: string | null;
  onSelect: (frameId: string) => void;
}) {
  return (
    <section aria-labelledby="run-story-nodes-title" className="min-w-0">
      <div className="mb-3 flex items-center justify-between gap-2">
        <h2 id="run-story-nodes-title" className="text-sm font-medium text-foreground">
          Workflow nodes
        </h2>
        <Badge variant="secondary" className="font-mono text-[9px]">
          {nodes.length}
        </Badge>
      </div>
      {nodes.length === 0 ? (
        <p className="text-xs leading-5 text-muted-foreground">
          This legacy run has no durable workflow-frame index.
        </p>
      ) : (
        <ol className="space-y-1" aria-label="Workflow node attempts">
          {nodes.map((node) => {
            const selected = node.latest_frame_id === selectedFrameId;
            return (
              <li key={node.node_key} className={node.parent_frame_id ? "pl-3" : undefined}>
                <button
                  type="button"
                  aria-current={selected ? "step" : undefined}
                  onClick={() => onSelect(node.latest_frame_id)}
                  className={[
                    "grid w-full grid-cols-[1.25rem_1fr] gap-2 rounded border px-2 py-2 text-left",
                    "focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2",
                    selected
                      ? "border-foreground/50 bg-foreground/[0.06]"
                      : "border-admin-border/60 hover:bg-foreground/[0.03]",
                  ].join(" ")}
                >
                  <span className="font-mono text-[10px] text-muted-foreground" aria-hidden>
                    {String(node.node_order + 1).padStart(2, "0")}
                  </span>
                  <span className="min-w-0">
                    <span className="block truncate font-mono text-[11px] text-foreground">
                      {node.node_id}
                    </span>
                    <span className="mt-1 flex flex-wrap gap-1 font-mono text-[9px] text-muted-foreground">
                      <span>{node.node_kind}</span>
                      {node.iteration_index ? (
                        <>
                          <span aria-hidden>·</span>
                          <span>iteration {node.iteration_index}</span>
                        </>
                      ) : null}
                      <span aria-hidden>·</span>
                      <span>{node.status}</span>
                      <span aria-hidden>·</span>
                      <span>{node.frame_ids.length} attempt{node.frame_ids.length === 1 ? "" : "s"}</span>
                    </span>
                  </span>
                </button>
              </li>
            );
          })}
        </ol>
      )}
    </section>
  );
}
