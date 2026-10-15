"use client";

import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { isJsonNumber, isJsonObject, isJsonValue, type JsonValue } from "@/app/lib/json-value";
import {
  readVisualHtmlRendering,
  subscribeVisualHtmlRendering,
} from "@/app/lib/visual-html-preference";
import {
  VISUAL_HTML_SANDBOX,
  VISUAL_HTML_SIZE_MESSAGE,
  VISUAL_HTML_THEME_MESSAGE,
  buildVisualHtmlDocument,
  themeTokenCss,
  type VisualHtmlDocumentResult,
} from "./visual-html-document";
import { StreamedHtmlFrame, useSourceGrowing } from "./StreamedHtmlFrame";
import { DARK_QUERY, readVisualHtmlTheme } from "./visual-html-theme";
import { useVisualLink } from "./visual-link";

const COLLAPSED_MAX_HEIGHT = 560;
const MIN_HEIGHT = 48;
// Streaming replies grow the block chunk by chunk; rebuild the frame only once
// the source has settled so the page is not reloaded on every token.
const SETTLE_MS = 300;

/** The height a frame-bridge size message claims, or null for anything else. */
function readSizeMessage(event: MessageEvent): number | null {
  const data: JsonValue | undefined = isJsonValue(event.data) ? event.data : undefined;
  if (data === undefined || !isJsonObject(data) || data.type !== VISUAL_HTML_SIZE_MESSAGE) return null;
  const height = data.height;
  return isJsonNumber(height) && Number.isFinite(height) ? height : null;
}

function SourceView({ source }: { source: string }) {
  return (
    <pre className="m-0 max-h-[420px] overflow-auto rounded-md bg-muted p-2 font-mono text-[11px] leading-relaxed text-foreground">
      <code>{source}</code>
    </pre>
  );
}

function ToolbarButton({ onClick, pressed, children }: { onClick: () => void; pressed?: boolean; children: string }) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-pressed={pressed}
      className="rounded px-1.5 py-0.5 text-[11px] text-muted-foreground hover:bg-muted hover:text-foreground"
    >
      {children}
    </button>
  );
}

function frameMaxHeight(expanded: boolean): number {
  const viewportHeight = globalThis.window?.innerHeight ?? 800;
  return expanded ? Math.round(viewportHeight * 0.85) : COLLAPSED_MAX_HEIGHT;
}

function SandboxedFrame({ source, expanded }: { source: string; expanded: boolean }) {
  const containerRef = useRef<HTMLDivElement>(null);
  const frameRef = useRef<HTMLIFrameElement>(null);
  const loads = useRef(0);
  const [built, setBuilt] = useState<VisualHtmlDocumentResult | null>(null);
  const [contentHeight, setContentHeight] = useState(160);
  const [navigated, setNavigated] = useState(false);
  const [generation, setGeneration] = useState(0);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      const container = containerRef.current;
      if (!container) return;
      loads.current = 0;
      setNavigated(false);
      setBuilt(buildVisualHtmlDocument(source, readVisualHtmlTheme(container)));
    }, SETTLE_MS);
    return () => window.clearTimeout(timer);
  }, [source]);

  useEffect(() => {
    const onMessage = (event: MessageEvent) => {
      const frame = frameRef.current;
      // Only the frame's own window counts; its height claim is clamped below.
      if (!frame || event.source !== frame.contentWindow) return;
      const height = readSizeMessage(event);
      if (height !== null) setContentHeight(Math.max(MIN_HEIGHT, Math.min(4000, Math.ceil(height))));
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, []);

  const postTheme = useCallback(() => {
    const container = containerRef.current;
    const target = frameRef.current?.contentWindow;
    if (!container || !target) return;
    // Opaque-origin frame: "*" is the only target that reaches it. The
    // payload is the console's public color tokens, nothing else.
    target.postMessage({ type: VISUAL_HTML_THEME_MESSAGE, css: themeTokenCss(readVisualHtmlTheme(container)) }, "*");
  }, []);

  useEffect(() => {
    const query = window.matchMedia(DARK_QUERY);
    query.addEventListener("change", postTheme);
    return () => query.removeEventListener("change", postTheme);
  }, [postTheme]);

  const onLoad = () => {
    loads.current += 1;
    // The first load is our document. Any later load means the page navigated
    // its own frame (to a remote URL or a reload); stop showing it.
    if (loads.current > 1) setNavigated(true);
  };

  const maxHeight = frameMaxHeight(expanded);

  return (
    <div ref={containerRef} className="viz-root">
      {built === null ? (
        <div className="py-6 text-center text-[12px] text-muted-foreground">Preparing visualization…</div>
      ) : !built.ok ? (
        <div className="py-3 text-[12px] text-muted-foreground">Not shown: {built.error}.</div>
      ) : navigated ? (
        <div role="alert" className="flex flex-wrap items-center justify-between gap-2 py-3 text-[12px] text-foreground">
          <span>This page tried to navigate its frame and was stopped.</span>
          <ToolbarButton
            onClick={() => {
              loads.current = 0;
              setNavigated(false);
              setGeneration((value) => value + 1);
            }}
          >
            Reload
          </ToolbarButton>
        </div>
      ) : (
        <iframe
          key={generation}
          ref={frameRef}
          title="Agent visualization (sandboxed HTML)"
          sandbox={VISUAL_HTML_SANDBOX}
          srcDoc={built.document}
          referrerPolicy="no-referrer"
          allow=""
          loading="lazy"
          onLoad={onLoad}
          className="block w-full rounded-md border-0 bg-transparent"
          style={{ height: Math.min(contentHeight, maxHeight) }}
        />
      )}
    </div>
  );
}

/**
 * Every viz-html page is drawn as it streams, with scripts off. Its scripts
 * run (in the separate scripted frame) only after the operator allows them,
 * and only once the block has stopped growing, so the scripted page is not
 * reloaded on every token.
 */
export function VisualHtmlFrame({ source }: { source: string }) {
  const Link = useVisualLink();
  const enabled = useSyncExternalStore(subscribeVisualHtmlRendering, readVisualHtmlRendering, () => false);
  const [allowedOnce, setAllowedOnce] = useState(false);
  const [showSource, setShowSource] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const growing = useSourceGrowing(source);
  const scriptsAllowed = enabled || allowedOnce;
  const scripted = scriptsAllowed && !growing;

  return (
    <div className="viz-root not-prose my-3 rounded-lg border border-border bg-card p-2 text-foreground">
      <div className="mb-1.5 flex flex-wrap items-center justify-between gap-2 px-1">
        <span className="text-[11px] text-muted-foreground">
          {scripted ? "Interactive HTML · sandboxed, no network access" : "HTML · scripts off, no network access"}
        </span>
        <span className="flex items-center gap-1">
          <ToolbarButton onClick={() => setExpanded((value) => !value)} pressed={expanded}>
            {expanded ? "Collapse" : "Expand"}
          </ToolbarButton>
          <ToolbarButton onClick={() => setShowSource((value) => !value)} pressed={showSource}>
            {showSource ? "Hide source" : "Source"}
          </ToolbarButton>
        </span>
      </div>
      {showSource ? <SourceView source={source} /> : null}
      <div className={showSource ? "hidden" : undefined}>
        {scripted ? (
          <SandboxedFrame source={source} expanded={expanded} />
        ) : (
          <StreamedHtmlFrame source={source} maxHeight={frameMaxHeight(expanded)} />
        )}
      </div>
      {scriptsAllowed || showSource ? null : (
        <div className="mt-1.5 flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted px-3 py-2 text-[12px]">
          <span className="text-muted-foreground">
            Scripts in this page are off. Turn them on in{" "}
            <Link href="/workspace/settings" className="text-foreground underline underline-offset-2">
              Settings
            </Link>
            , or run them once.
          </span>
          <button
            type="button"
            onClick={() => setAllowedOnce(true)}
            className="rounded-md border border-border bg-card px-2.5 py-1 text-[12px] font-medium text-foreground hover:bg-muted"
          >
            Run scripts once
          </button>
        </div>
      )}
    </div>
  );
}
