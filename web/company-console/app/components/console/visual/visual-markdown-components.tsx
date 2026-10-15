"use client";

import { Component, useMemo, useState, type ComponentProps, type ReactNode } from "react";
import type { Components, ExtraProps } from "react-markdown";
import { UNTRUSTED_MARKDOWN_COMPONENTS } from "../untrusted-markdown-components";
import { detectVisualFenceInPre, type VisualFence } from "./visual-fence";
import { VisualHtmlFrame } from "./VisualHtmlFrame";
import { parseVisualSpec } from "./visual-spec";
import { VisualSpecView } from "./VisualSpecView";

const MAX_LISTED_ERRORS = 6;

/** A chart bug must not take the whole transcript down with it. */
class VisualErrorBoundary extends Component<{ source: string; children: ReactNode }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  componentDidUpdate(previous: { source: string }) {
    if (previous.source !== this.props.source && this.state.failed) this.setState({ failed: false });
  }

  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div className="viz-root not-prose my-3 rounded-lg border border-dashed border-border p-3 text-[12px] text-muted-foreground">
        This visualization could not be drawn.
      </div>
    );
  }
}

function SpecProblem({ errors, source }: { errors: string[]; source: string }) {
  const [open, setOpen] = useState(false);
  const incomplete = errors.length === 1 && errors[0].startsWith("spec: not valid JSON") && !source.trimEnd().endsWith("}");
  return (
    <div className="viz-root not-prose my-3 rounded-lg border border-dashed border-border p-3 text-[12px] text-foreground">
      <div className="flex items-center justify-between gap-2">
        <span className="font-medium">
          {incomplete ? "Visualization spec is incomplete" : "Visualization not shown: the spec did not validate"}
        </span>
        <button
          type="button"
          onClick={() => setOpen((value) => !value)}
          aria-expanded={open}
          className="text-[11px] text-muted-foreground hover:text-foreground"
        >
          {open ? "Hide source" : "Source"}
        </button>
      </div>
      {incomplete ? null : (
        <div role="list" className="mt-1.5 space-y-0.5 font-mono text-[11px] text-muted-foreground">
          {errors.slice(0, MAX_LISTED_ERRORS).map((error) => (
            <div role="listitem" key={error}>
              {error}
            </div>
          ))}
          {errors.length > MAX_LISTED_ERRORS ? <div>…and {errors.length - MAX_LISTED_ERRORS} more</div> : null}
        </div>
      )}
      {open ? (
        <pre className="m-0 mt-2 max-h-[320px] overflow-auto rounded-md bg-muted p-2 font-mono text-[11px] text-foreground">
          <code>{source}</code>
        </pre>
      ) : null}
    </div>
  );
}

function VisualSpecFence({ source }: { source: string }) {
  const result = useMemo(() => parseVisualSpec(source), [source]);
  return result.ok ? <VisualSpecView spec={result.spec} /> : <SpecProblem errors={result.errors} source={source} />;
}

export function VisualFenceBlock({ fence }: { fence: VisualFence }) {
  return (
    <VisualErrorBoundary source={fence.source}>
      {fence.kind === "spec" ? <VisualSpecFence source={fence.source} /> : <VisualHtmlFrame source={fence.source} />}
    </VisualErrorBoundary>
  );
}

/** The single detector: a fenced block whose language is `viz` or `viz-html`. */
export function VisualAwarePre({ node, ...rest }: ComponentProps<"pre"> & ExtraProps) {
  const fence = detectVisualFenceInPre(node);
  if (!fence) return <pre {...rest} />;
  return <VisualFenceBlock fence={fence} />;
}

/** Untrusted-markdown policy plus visualization fences, for model replies. */
export const VISUAL_MARKDOWN_COMPONENTS: Components = {
  ...UNTRUSTED_MARKDOWN_COMPONENTS,
  pre: VisualAwarePre,
};
