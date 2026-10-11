"use client";

import { isValidElement, type ReactNode } from "react";
import type { Components } from "react-markdown";
import { isStringValue } from "@/app/lib/json-value";
import { OpenUIVisual } from "./OpenUIVisual";
import { UNTRUSTED_MARKDOWN_COMPONENTS } from "./untrusted-markdown-components";

export function visualMarkdownComponents(isStreaming: boolean, enabled = true): Components {
  return {
    ...UNTRUSTED_MARKDOWN_COMPONENTS,
    pre: ({ node: _node, children, ...props }) => {
      const code = isValidElement<{ className?: string; children?: ReactNode }>(children) ? children : null;
      if (enabled && process.env.NEXT_PUBLIC_COMPANY_OPENUI !== "0" && code?.props.className?.toLowerCase() === "language-openui" && isStringValue(code.props.children)) {
        return <OpenUIVisual source={code.props.children.replace(/\n$/, "")} isStreaming={isStreaming} />;
      }
      return <pre {...props}>{children}</pre>;
    },
  };
}

export const VISUAL_MARKDOWN_COMPONENTS = visualMarkdownComponents(false);
