"use client";

import { useQuery } from "@tanstack/react-query";
import * as d3 from "d3";
import { RefreshCw } from "lucide-react";
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type RefObject,
} from "react";

import {
  areaPalette,
  buildCodeTree,
  CHURN_STOPS,
  churnColor,
  churnRatio,
  hottestFiles,
  isKnownScope,
  LOOSE_FILE_COLOR,
  maxEdits,
  OTHER_AREA_COLOR,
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
type Point = { x: number; y: number };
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

/** Fill of every drawn node, computed once per layout and color mode. */
function computeFills(
  nodes: readonly LaidOut[],
  colorBy: ColorBy,
  globalMax: number,
  areaColors: ReadonlyMap<string, string>,
): Map<string, string> {
  const fills = new Map<string, string>();
  for (const node of nodes) {
    if (!node.data.file) continue;
    if (colorBy === "churn") {
      fills.set(node.data.path, churnColor(churnRatio(node.data.edits, globalMax)));
      continue;
    }
    let area: LaidOut = node;
    while (area.depth > 1 && area.parent) area = area.parent;
    fills.set(node.data.path, area.data.file ? LOOSE_FILE_COLOR : (areaColors.get(area.data.path) ?? OTHER_AREA_COLOR));
  }
  return fills;
}

/**
 * The treemap boxes. Memoized on its props, none of which change while the
 * pointer moves, so a mousemove never reconciles these thousands of elements.
 */
const TreemapNodes = memo(function TreemapNodes({
  nodes,
  fills,
  scope,
  onZoom,
  onHoverFile,
}: {
  nodes: readonly LaidOut[];
  fills: ReadonlyMap<string, string>;
  scope: string;
  onZoom: (path: string) => void;
  onHoverFile: (file: CodeMapFile) => void;
}) {
  return (
    <>
      {nodes.map((node) => {
        const w = node.x1 - node.x0;
        const h = node.y1 - node.y0;
        if (w < 1 || h < 1) return null;
        const file = node.data.file;
        if (!file) {
          if (node.depth !== 1) return null;
          return (
            <g key={node.data.path} onClick={() => onZoom(node.data.path)} className="cursor-zoom-in">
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
        const fill = fills.get(file.path) ?? OTHER_AREA_COLOR;
        const zoomTarget = zoomTargetFor(scope, file.path);
        const textFill = prefersDarkText(fill) ? "#111827" : "#f8fafc";
        return (
          <g
            key={file.path}
            onMouseMove={() => onHoverFile(file)}
            onClick={() => zoomTarget && onZoom(zoomTarget)}
            className={zoomTarget ? "cursor-zoom-in" : undefined}
          >
            <rect x={node.x0} y={node.y0} width={w} height={h} fill={fill} />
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
    </>
  );
});

/**
 * Tooltip for the hovered file. Its position follows the pointer through a
 * ref the parent writes to directly, so pointer movement re-renders nothing.
 */
function HoverTooltip({
  file,
  days,
  pointer,
  width,
  height,
  elementRef,
}: {
  file: CodeMapFile;
  days: number;
  pointer: { readonly current: Point };
  width: number;
  height: number;
  elementRef: RefObject<HTMLDivElement>;
}) {
  useLayoutEffect(() => placeTooltip(elementRef.current, pointer.current, width, height), [file, pointer, width, height, elementRef]);
  const cut = file.path.lastIndexOf("/") + 1;
  return (
    <div
      ref={elementRef}
      role="tooltip"
      className="pointer-events-none absolute z-10 max-w-[22rem] rounded-md border border-border bg-popover px-3 py-2 text-xs text-popover-foreground shadow-md"
    >
      <p className="break-all font-mono">
        <span className="text-muted-foreground">{file.path.slice(0, cut)}</span>
        {file.path.slice(cut)}
      </p>
      <p className="mt-1">
        {grouped.format(file.lines)} lines · <span className="font-semibold">{file.edits}</span>{" "}
        {file.edits === 1 ? "edit" : "edits"} in {days}d{file.test ? " · test" : ""}
      </p>
    </div>
  );
}

function placeTooltip(element: HTMLDivElement | null, point: Point, width: number, height: number) {
  if (!element) return;
  element.style.left = `${Math.min(point.x + 14, Math.max(0, width - 300))}px`;
  element.style.top = `${point.y + 18 > height - 56 ? point.y - 56 : point.y + 18}px`;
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
  const [hover, setHover] = useState<CodeMapFile | null>(null);
  const pointer = useRef<Point>({ x: 0, y: 0 });
  const tooltipRef = useRef<HTMLDivElement>(null);
  const [mapRef, mapElement, width] = useElementWidth();
  const height = Math.round(Math.min(620, Math.max(360, width * 0.62)));

  const files = useMemo(() => data?.files ?? [], [data]);
  const globalMax = useMemo(() => maxEdits(files), [files]);
  const tree = useMemo(() => buildCodeTree(files, scope, { includeTests }), [files, scope, includeTests]);
  const nodes = useMemo(() => layoutTree(tree, width, height), [tree, width, height]);
  const palette = useMemo(() => areaPalette(tree.children), [tree]);
  const fills = useMemo(
    () => computeFills(nodes, colorBy, globalMax, palette.colors),
    [nodes, colorBy, globalMax, palette],
  );
  const hoveredNode = useMemo(
    () => (hover ? (nodes.find((node) => node.data.file?.path === hover.path) ?? null) : null),
    [nodes, hover],
  );
  const totals = useMemo(() => scopeTotals(files, scope), [files, scope]);
  const hottest = useMemo(
    () => hottestFiles(files, scope, { includeTests, limit: HOT_LIMIT }),
    [files, scope, includeTests],
  );

  useEffect(() => {
    if (data && !isKnownScope(data.files, scope)) setScope("");
  }, [data, scope]);

  useEffect(() => setHover(null), [scope, includeTests]);

  const hoverFile = useCallback((file: CodeMapFile) => setHover(file), []);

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

  function trackPointer(event: MouseEvent) {
    const bounds = mapElement?.getBoundingClientRect();
    if (!bounds) return;
    pointer.current = { x: event.clientX - bounds.left, y: event.clientY - bounds.top };
    placeTooltip(tooltipRef.current, pointer.current, width, height);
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
          onMouseMove={trackPointer}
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
              <TreemapNodes nodes={nodes} fills={fills} scope={scope} onZoom={setScope} onHoverFile={hoverFile} />
              {hoveredNode ? (
                <rect
                  x={hoveredNode.x0}
                  y={hoveredNode.y0}
                  width={hoveredNode.x1 - hoveredNode.x0}
                  height={hoveredNode.y1 - hoveredNode.y0}
                  fill="none"
                  stroke="#f8fafc"
                  strokeWidth={1.5}
                  pointerEvents="none"
                />
              ) : null}
            </svg>
          )}
          {hover ? (
            <HoverTooltip
              file={hover}
              days={data.days}
              pointer={pointer}
              width={width}
              height={height}
              elementRef={tooltipRef}
            />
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
              {palette.legend.map((entry) => (
                <li key={entry.name} className="flex items-center gap-1">
                  <span aria-hidden="true" className="size-2 rounded-sm" style={{ background: entry.color }} />
                  <span className="font-mono">{entry.name}</span>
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
