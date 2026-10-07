"use client";

import { useEffect, useRef, useState, type ComponentType } from "react";
import { createPortal } from "react-dom";
import type { StreamHtmlProps } from "@alphanimble/streamhtml";
import { VISUAL_HTML_MAX_CHARS, themeTokenCss } from "./visual-html-document";
import {
  STREAM_FRAME_ROOT_ID,
  STREAM_FRAME_SANDBOX,
  STREAM_FRAME_THEME_ID,
  buildStreamFrameShell,
  configureStreamSanitizer,
  guardStaticFrameDocument,
} from "./visual-html-stream";
import { DARK_QUERY, readVisualHtmlTheme } from "./visual-html-theme";

const MIN_HEIGHT = 48;
const MAX_HEIGHT = 4000;
// A block whose source has not grown for this long is treated as finished:
// streamhtml then drops the caret and sanitizes the whole page.
export const STREAM_SETTLE_MS = 600;

type StreamHtmlComponent = ComponentType<StreamHtmlProps>;

// Loaded on first use: chat replies without a viz-html block never fetch it,
// and the server render (which never draws the frame) never loads it.
let streamHtmlModule: Promise<StreamHtmlComponent> | null = null;
function loadStreamHtml(): Promise<StreamHtmlComponent> {
  streamHtmlModule ??= import("@alphanimble/streamhtml").then((module) => {
    configureStreamSanitizer(module);
    return module.StreamHtml;
  });
  return streamHtmlModule;
}

/**
 * True while `source` keeps changing. Starts false, so a reply that is already
 * complete (history, reload) renders sanitized right away.
 */
export function useSourceGrowing(source: string, settleMs = STREAM_SETTLE_MS): boolean {
  const first = useRef(true);
  const [growing, setGrowing] = useState(false);
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    setGrowing(true);
    const timer = window.setTimeout(() => setGrowing(false), settleMs);
    return () => window.clearTimeout(timer);
  }, [source, settleMs]);
  return growing;
}

/**
 * An agent's ```viz-html page drawn as it streams, with no script, in the
 * frame described in visual-html-stream.ts.
 */
export function StreamedHtmlFrame({ source, maxHeight }: { source: string; maxHeight: number }) {
  const containerRef = useRef<HTMLDivElement>(null);
  const frameRef = useRef<HTMLIFrameElement>(null);
  const [shell, setShell] = useState<string | null>(null);
  const [root, setRoot] = useState<HTMLElement | null>(null);
  const [StreamHtml, setStreamHtml] = useState<StreamHtmlComponent | null>(null);
  const [loadFailed, setLoadFailed] = useState(false);
  const [contentHeight, setContentHeight] = useState(MIN_HEIGHT);
  const growing = useSourceGrowing(source);
  const tooLarge = source.length > VISUAL_HTML_MAX_CHARS;

  // The shell is built once, with the theme of the moment; later theme
  // changes rewrite its theme <style> instead of reloading the frame.
  useEffect(() => {
    const container = containerRef.current;
    if (container) setShell(buildStreamFrameShell(readVisualHtmlTheme(container)));
  }, []);

  useEffect(() => {
    let cancelled = false;
    loadStreamHtml().then(
      (component) => {
        if (!cancelled) setStreamHtml(() => component);
      },
      () => {
        if (!cancelled) setLoadFailed(true);
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    const query = window.matchMedia(DARK_QUERY);
    const applyTheme = () => {
      const container = containerRef.current;
      const style = frameRef.current?.contentDocument?.getElementById(STREAM_FRAME_THEME_ID);
      if (container && style) style.textContent = themeTokenCss(readVisualHtmlTheme(container));
    };
    query.addEventListener("change", applyTheme);
    return () => query.removeEventListener("change", applyTheme);
  }, []);

  // The frame cannot run script, so the console measures it from outside.
  useEffect(() => {
    const doc = root?.ownerDocument;
    if (!doc) return;
    const unguard = guardStaticFrameDocument(doc);
    const measure = () => {
      const height = Math.ceil(doc.documentElement.getBoundingClientRect().height);
      if (height > 0) setContentHeight(Math.max(MIN_HEIGHT, Math.min(MAX_HEIGHT, height)));
    };
    const observer = new ResizeObserver(measure);
    observer.observe(doc.documentElement);
    measure();
    return () => {
      observer.disconnect();
      unguard();
    };
  }, [root]);

  const onLoad = () => {
    // Our shell is the only document this frame ever loads: it has no script,
    // and link activation is cancelled, so a second load does not happen.
    setRoot(frameRef.current?.contentDocument?.getElementById(STREAM_FRAME_ROOT_ID) ?? null);
  };

  if (tooLarge) {
    return (
      <div className="py-3 text-[12px] text-muted-foreground">
        Not shown: the HTML block is larger than {VISUAL_HTML_MAX_CHARS} characters.
      </div>
    );
  }

  return (
    <div ref={containerRef} className="viz-root">
      {loadFailed ? (
        <div className="py-3 text-[12px] text-muted-foreground">Not shown: the HTML renderer did not load.</div>
      ) : shell === null ? null : (
        <iframe
          ref={frameRef}
          title="Agent visualization (HTML, scripts off)"
          sandbox={STREAM_FRAME_SANDBOX}
          srcDoc={shell}
          referrerPolicy="no-referrer"
          allow=""
          onLoad={onLoad}
          className="block w-full rounded-md border-0 bg-transparent"
          style={{ height: Math.min(contentHeight, maxHeight) }}
        />
      )}
      {root && StreamHtml
        ? createPortal(
            <StreamHtml isStreaming={growing} memoizeBlocks>
              {source}
            </StreamHtml>,
            root,
          )
        : null}
    </div>
  );
}
