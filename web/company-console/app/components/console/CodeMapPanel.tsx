"use client";

import { useQuery } from "@tanstack/react-query";
import * as d3 from "d3";
import { RefreshCw } from "lucide-react";
import { useEffect, useMemo, useState, type KeyboardEvent, type MouseEvent } from "react";

import {
  AREA_COLORS,
  buildCodeTree,
  CHURN_STOPS,
  churnColor,
  churnRatio,
  hottestFiles,
  isKnownScope,
  maxEdits,
  parentScope,
  parseCodeMapDocument,
  prefersDarkText,
  scopeSegments,
  scopeTotals,
  zoomTargetFor,
  type CodeMapDocument,
  type CodeMapFile,
  type CodeMapNode,
} from "@/app/lib/code-map-model";
import type { JsonValue } from "@/app/lib/json-value";
import { cn } from "@/app/lib/utils";

const DAYS = 60;
const HOT_LIMIT = 8;
/** Label band on each directory directly under the current scope. */
const HEADER_PX = 16;

type ColorBy = "churn" | "area";
type Hover = { file: CodeMapFile; x: number; y: number };
type LaidOut = d3.HierarchyRectangularNode<CodeMapNode>;

const compact = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 2 });
const grouped = new Intl.NumberFormat("en");

function formatCount(value: number): string {
  return value >= 1_000_000 ? compact.format(value) : grouped.format(value);
}

function useCodeMap() {
  return useQuery({
    queryKey: ["hsm", "code-map", DAYS],
    queryFn: async (): Promise<CodeMapDocument> => {
      const response = await fetch(`/api/code-map?days=${DAYS}`, { cache: "no-store" });
      if (!response.ok) throw new Error(`Code map ${response.status}`);
      const body: JsonValue = await response.json();
      const document = parseCodeMapDocument(body);
      if (!document) throw new Error("The code map response had an unexpected shape.");
      return document;
    },
    refetchOnWindowFocus: false,
    retry: 1,
  });
}

// A callback ref, not a ref object: the map element mounts only after the
// data loads, so an effect keyed on a ref object would never see it.
function useElementWidth(): [(element: HTMLDivElement | null) => void, HTMLDivElement | null, number] {
  const [element, setElement] = useState<HTMLDivElement | null>(null);
  const [width, setWidth] = useState(0);
  useEffect(() => {
    if (!element) return;
    const observer = new ResizeObserver(([entry]) => setWidth(Math.floor(entry?.contentRect.width ?? 0)));
    observer.observe(element);
    return () => observer.disconnect();
  }, [element]);
  return [setElement, element, width];
}

function layoutTree(tree: CodeMapNode, width: number, height: number): LaidOut[] {
  if (width <= 0 || tree.lines <= 0) return [];
  const root = d3
    .hierarchy(tree, (node) => (node.file ? null : node.children))
    .sum((node) => (node.file ? Math.max(1, node.lines) : 0))
    .sort((a, b) => (b.value ?? 0) - (a.value ?? 0));
  const laidOut = d3
    .treemap<CodeMapNode>()
    .tile(d3.treemapSquarify)
    .size([width, height])
    .paddingInner(1)
    .paddingTop((node) => (node.depth === 1 ? HEADER_PX : 0))
    .round(true)(root);
  return laidOut.descendants().slice(1);
}

function Stat({ value, label }: { value: string; label: string }) {
  return (
    <div className="min-w-0">
      <p className="font-mono text-2xl font-semibold tabular-nums">{value}</p>
      <p className="text-xs text-muted-foreground">{label}</p>
    </div>
  );
}

function ToggleButton({ pressed, onClick, children }: { pressed: boolean; onClick: () => void; children: string }) {
  return (
    <button
      type="button"
      aria-pressed={pressed}
      onClick={onClick}
      className={cn(
        "rounded px-1.5 py-0.5 text-xs transition-colors",
        pressed ? "text-foreground underline underline-offset-4" : "text-muted-foreground hover:text-foreground",
      )}
    >
      {children}
    </button>
  );
}

export function CodeMapPanel() {
  const { data, isLoading, isError, error, refetch, isFetching } = useCodeMap();
  const [scope, setScope] = useState("");
  const [colorBy, setColorBy] = useState<ColorBy>("churn");
  const [includeTests, setIncludeTests] = useState(true);
  const [hover, setHover] = useState<Hover | null>(null);
  const [mapRef, mapElement, width] = useElementWidth();
  const height = Math.round(Math.min(620, Math.max(360, width * 0.62)));

  const files = useMemo(() => data?.files ?? [], [data]);
  const globalMax = useMemo(() => maxEdits(files), [files]);
  const tree = useMemo(() => buildCodeTree(files, scope, { includeTests }), [files, scope, includeTests]);
  const nodes = useMemo(() => layoutTree(tree, width, height), [tree, width, height]);
  const areaIndex = useMemo(() => new Map(tree.children.map((child, index) => [child.name, index])), [tree]);
  const totals = useMemo(() => scopeTotals(files, scope), [files, scope]);
  const hottest = useMemo(
    () => hottestFiles(files, scope, { includeTests, limit: HOT_LIMIT }),
    [files, scope, includeTests],
  );

  useEffect(() => {
    if (data && !isKnownScope(data.files, scope)) setScope("");
  }, [data, scope]);

  useEffect(() => setHover(null), [scope, includeTests]);

  if (isLoading) {
    return <p className="py-5 text-sm text-muted-foreground">Measuring source files and recent commits…</p>;
  }

  if (isError || !data) {
    return (
      <section className="space-y-3 py-4">
        <p className="text-sm text-destructive">Could not load the code map.</p>
        {error instanceof Error ? <p className="font-mono text-xs text-muted-foreground">{error.message}</p> : null}
        <button type="button" onClick={() => void refetch()} className="text-sm underline underline-offset-4">
          Try again
        </button>
      </section>
    );
  }

  const repoName = data.root.split("/").filter(Boolean).pop() ?? "repository";
  const scopePrefix = scope === "" ? "" : `${scope}/`;
  const hotMax = hottest[0]?.edits ?? 0;

  function fillFor(node: LaidOut): string {
    if (colorBy === "churn") return churnColor(churnRatio(node.data.edits, globalMax));
    const area = node.ancestors().find((ancestor) => ancestor.depth === 1) ?? node;
    return AREA_COLORS[(areaIndex.get(area.data.name) ?? 0) % AREA_COLORS.length];
  }

  function trackHover(event: MouseEvent, file: CodeMapFile) {
    const bounds = mapElement?.getBoundingClientRect();
    if (!bounds) return;
    setHover({ file, x: event.clientX - bounds.left, y: event.clientY - bounds.top });
  }

  function zoomOut(event?: MouseEvent) {
    event?.preventDefault();
    setScope((current) => parentScope(current));
  }

  function onMapKey(event: KeyboardEvent) {
    if (event.key === "Escape" && scope !== "") {
      event.preventDefault();
      zoomOut();
    }
  }

  return (
    <div className="space-y-6">
      <section aria-label="Scope totals" className="grid grid-cols-2 gap-4 border-b border-border pb-4 sm:grid-cols-4">
        <Stat value={formatCount(totals.lines)} label="lines of code" />
        <Stat value={formatCount(totals.files)} label="files" />
        <Stat
          value={`${totals.lines > 0 ? Math.round((totals.testLines / totals.lines) * 100) : 0}%`}
          label="of lines are tests"
        />
        <Stat value={formatCount(totals.edits)} label={`file edits, last ${data.days} days`} />
      </section>

      <section aria-labelledby="code-map-heading" className="space-y-2">
        <h2 id="code-map-heading" className="sr-only">
          Treemap
        </h2>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <nav aria-label="Map scope" className="flex min-w-0 flex-wrap items-center gap-1 font-mono text-xs">
            <button
              type="button"
              onClick={() => setScope("")}
              className={cn(scope === "" ? "text-foreground" : "text-muted-foreground hover:text-foreground")}
            >
              {repoName}
            </button>
            {scopeSegments(scope).map((segment) => (
              <span key={segment.path} className="flex items-center gap-1">
                <span className="text-muted-foreground">/</span>
                <button
                  type="button"
                  onClick={() => setScope(segment.path)}
                  className={cn(segment.path === scope ? "text-foreground" : "text-muted-foreground hover:text-foreground")}
                >
                  {segment.label}
                </button>
              </span>
            ))}
          </nav>
          <div className="flex items-center gap-1">
            <span className="text-xs text-muted-foreground">Color</span>
            <ToggleButton pressed={colorBy === "churn"} onClick={() => setColorBy("churn")}>
              Churn
            </ToggleButton>
            <ToggleButton pressed={colorBy === "area"} onClick={() => setColorBy("area")}>
              Area
            </ToggleButton>
            <span aria-hidden="true" className="mx-1 h-3 w-px bg-border" />
            <ToggleButton pressed={includeTests} onClick={() => setIncludeTests((value) => !value)}>
              Tests
            </ToggleButton>
            <button
              type="button"
              onClick={() => void refetch()}
              disabled={isFetching}
              aria-label="Measure again"
              className="ml-2 inline-flex size-7 items-center justify-center rounded-md border border-border transition-colors hover:bg-muted disabled:opacity-60"
            >
              <RefreshCw className={cn("size-3.5", isFetching && "animate-spin")} aria-hidden="true" />
            </button>
          </div>
        </div>

        <div
          ref={mapRef}
          tabIndex={0}
          onKeyDown={onMapKey}
          onContextMenu={scope === "" ? undefined : zoomOut}
          onMouseLeave={() => setHover(null)}
          className="relative overflow-hidden rounded-sm bg-muted/40 outline-none focus-visible:ring-1 focus-visible:ring-ring"
          style={{ height }}
        >
          {width === 0 ? null : nodes.length === 0 ? (
            <p className="p-4 text-sm text-muted-foreground">
              {includeTests ? "No source files here." : "Only test files here. Turn Tests on to show them."}
            </p>
          ) : (
            <svg
              width={width}
              height={height}
              role="img"
              aria-label={`Treemap of ${scope || repoName}: box size is lines of code, color is ${colorBy === "churn" ? `edits in the last ${data.days} days` : "top-level area"}.`}
            >
              {nodes.map((node) => {
                const w = node.x1 - node.x0;
                const h = node.y1 - node.y0;
                if (w < 1 || h < 1) return null;
                const file = node.data.file;
                if (!file) {
                  if (node.depth !== 1) return null;
                  return (
                    <g key={node.data.path} onClick={() => setScope(node.data.path)} className="cursor-zoom-in">
                      <rect x={node.x0} y={node.y0} width={w} height={h} className="fill-muted" />
                      {w > 28 ? (
                        <svg x={node.x0} y={node.y0} width={w} height={HEADER_PX} overflow="hidden">
                          <text x={3} y={12} fontSize={11} className="fill-muted-foreground font-mono">
                            {node.data.name}/
                          </text>
                        </svg>
                      ) : null}
                    </g>
                  );
                }
                const fill = fillFor(node);
                const zoomTarget = zoomTargetFor(scope, file.path);
                const textFill = prefersDarkText(fill) ? "#111827" : "#f8fafc";
                return (
                  <g
                    key={file.path}
                    onMouseMove={(event) => trackHover(event, file)}
                    onClick={() => zoomTarget && setScope(zoomTarget)}
                    className={zoomTarget ? "cursor-zoom-in" : undefined}
                  >
                    <rect
                      x={node.x0}
                      y={node.y0}
                      width={w}
                      height={h}
                      fill={fill}
                      stroke={hover?.file.path === file.path ? "#f8fafc" : "none"}
                      strokeWidth={1.5}
                    />
                    {w > 56 && h > 28 ? (
                      <svg x={node.x0} y={node.y0} width={w} height={h} overflow="hidden" pointerEvents="none">
                        <text x={4} y={13} fontSize={11} fill={textFill}>
                          {node.data.name}
                        </text>
                        <text x={4} y={26} fontSize={10} fill={textFill} opacity={0.7}>
                          {grouped.format(file.lines)} lines
                        </text>
                      </svg>
                    ) : null}
                  </g>
                );
              })}
            </svg>
          )}
          {hover ? (
            <div
              role="tooltip"
              className="pointer-events-none absolute z-10 max-w-[22rem] rounded-md border border-border bg-popover px-3 py-2 text-xs text-popover-foreground shadow-md"
              style={{
                left: Math.min(hover.x + 14, Math.max(0, width - 300)),
                top: hover.y + 18 > height - 56 ? hover.y - 56 : hover.y + 18,
              }}
            >
              <p className="break-all font-mono">
                <span className="text-muted-foreground">{hover.file.path.slice(0, hover.file.path.lastIndexOf("/") + 1)}</span>
                {hover.file.path.slice(hover.file.path.lastIndexOf("/") + 1)}
              </p>
              <p className="mt-1">
                {grouped.format(hover.file.lines)} lines · <span className="font-semibold">{hover.file.edits}</span>{" "}
                {hover.file.edits === 1 ? "edit" : "edits"} in {data.days}d{hover.file.test ? " · test" : ""}
              </p>
            </div>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
          {colorBy === "churn" ? (
            <div className="flex items-center gap-2">
              <span>0</span>
              <span
                aria-hidden="true"
                className="h-1.5 w-28 rounded-full"
                style={{ background: `linear-gradient(to right, ${CHURN_STOPS.join(", ")})` }}
              />
              <span>
                {globalMax} edits in {data.days} days
              </span>
            </div>
          ) : (
            <ul className="flex flex-wrap gap-x-3 gap-y-1">
              {tree.children.slice(0, AREA_COLORS.length).map((child, index) => (
                <li key={child.path} className="flex items-center gap-1">
                  <span aria-hidden="true" className="size-2 rounded-sm" style={{ background: AREA_COLORS[index] }} />
                  <span className="font-mono">{child.name}</span>
                </li>
              ))}
            </ul>
          )}
          <span>Click to zoom in. Right click or Esc to zoom out.</span>
        </div>
      </section>

      <section aria-labelledby="hottest-heading" className="space-y-2">
        <h2 id="hottest-heading" className="text-sm font-semibold">
          Hottest files here
        </h2>
        {hottest.length === 0 ? (
          <p className="text-sm text-muted-foreground">No file here was edited in the last {data.days} days.</p>
        ) : (
          <ol className="space-y-1">
            {hottest.map((file) => (
              <li key={file.path} className="grid grid-cols-[minmax(0,1fr)_minmax(6rem,12rem)_2.5rem] items-center gap-3">
                <span className="truncate font-mono text-xs" title={file.path}>
                  {file.path.startsWith(scopePrefix) ? file.path.slice(scopePrefix.length) : file.path}
                </span>
                <span aria-hidden="true" className="h-1.5 rounded-full bg-muted">
                  <span
                    className="block h-full rounded-full"
                    style={{
                      width: `${hotMax > 0 ? Math.max(4, (file.edits / hotMax) * 100) : 0}%`,
                      background: churnColor(churnRatio(file.edits, globalMax)),
                    }}
                  />
                </span>
                <span className="text-right font-mono text-xs tabular-nums">{file.edits}</span>
              </li>
            ))}
          </ol>
        )}
      </section>

      <p className="text-xs text-muted-foreground">
        Tracked Rust, TypeScript, JavaScript, CSS, Python, and Luau files at{" "}
        <span className="font-mono">{data.head?.slice(0, 8) ?? "no commit"}</span>. Box size is lines; edits count
        non-merge commits on the checked-out branch that touched the file. Measured{" "}
        {new Date(data.generatedAt).toLocaleString()}.
      </p>
    </div>
  );
}
