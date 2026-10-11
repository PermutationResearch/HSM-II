"use client";

import { memo, useMemo } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import type { NotebookSource } from "@/app/lib/notebook-sources";
import { cn } from "@/app/lib/utils";

import { visualMarkdownComponents } from "./visual-markdown-components";

const PROSE =
  "prose prose-invert prose-sm max-w-none prose-p:my-2 prose-headings:my-2 prose-li:my-0.5 prose-a:text-[#8ab4ff]";

type Props = {
  text: string;
  sources?: NotebookSource[];
  className?: string;
  onSourceClick?: (source: NotebookSource) => void;
  isStreaming?: boolean;
};

export const MarkdownWithSourceFootnotes = memo(function MarkdownWithSourceFootnotes({
  text,
  sources = [],
  className,
  onSourceClick,
  isStreaming = false,
}: Props) {
  const visualComponents = useMemo(() => visualMarkdownComponents(isStreaming), [isStreaming]);
  const sourceMap = useMemo(() => {
    const m = new Map<number, NotebookSource>();
    for (const s of sources) m.set(s.index, s);
    return m;
  }, [sources]);

  return (
    <div className={cn(PROSE, "notebook-markdown", className)}>
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        components={{
          ...visualComponents,
          sup: ({ children, ...props }) => {
            const ref = String(children ?? "").replace(/\D/g, "");
            const n = parseInt(ref, 10);
            const src = Number.isFinite(n) ? sourceMap.get(n) : undefined;
            if (!src) {
              return (
                <sup {...props} className="text-[10px] text-[#888888]">
                  {children}
                </sup>
              );
            }
            return (
              <button
                type="button"
                title={src.excerpt}
                className="mx-0.5 inline align-super text-[10px] font-medium text-[#8ab4ff] hover:underline"
                onClick={() => onSourceClick?.(src)}
              >
                [{n}]
              </button>
            );
          },
          section: ({ className: secClass, ...props }) => {
            const footnotesSection =
              secClass?.includes("footnotes") ||
              ("data-footnotes" in props && props["data-footnotes"] != null);
            if (footnotesSection) {
              return (
                <section
                  {...props}
                  className={cn(
                    secClass,
                    "mt-4 rounded-lg border border-[#2a2a2a] bg-[#0a0a0c] px-3 py-2 text-[11px]",
                  )}
                />
              );
            }
            return <section {...props} className={secClass} />;
          },
        }}
      >
        {text}
      </ReactMarkdown>
      {sources.length > 0 ? (
        <div className="mt-3 border-t border-[#222222] pt-2">
          <p className="mb-1.5 font-sans text-[10px] font-medium uppercase tracking-wide text-[#666666]">
            Notebook sources
          </p>
          <ul className="space-y-1">
            {sources.map((s) => (
              <li key={s.id}>
                <button
                  type="button"
                  className="w-full text-left font-sans text-[11px] text-[#999999] hover:text-[#cccccc]"
                  onClick={() => onSourceClick?.(s)}
                  title={s.excerpt}
                >
                  <span className="font-medium text-[#8ab4ff]">[{s.index}]</span> {s.title}
                  <span className="ml-1 text-[#555555]">— {s.excerpt.slice(0, 100)}…</span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </div>
  );
});
