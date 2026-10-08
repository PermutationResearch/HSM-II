"use client";

import { memo, useMemo } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";

import { cn } from "@/app/lib/utils";

import { visualMarkdownComponents } from "./visual-markdown-components";

const WORKSPACE_MARKDOWN_PROSE_CN = cn(
  "min-w-0 font-serif text-[14px] leading-relaxed text-[#c8c8c8]",
  "[&_a]:text-[#7ab8ff] [&_a]:underline-offset-2 hover:[&_a]:underline",
  "[&_code]:rounded [&_code]:bg-[#1a1a1a] [&_code]:px-1 [&_code]:font-mono [&_code]:text-[12px] [&_code]:text-[#e8c96b]",
  "[&_pre]:my-2 [&_pre]:overflow-x-auto [&_pre]:rounded-md [&_pre]:bg-[#0a0a0a] [&_pre]:p-2 [&_pre]:font-mono [&_pre]:text-[11px]",
  "[&_ul]:my-2 [&_ul]:list-disc [&_ul]:pl-5",
  "[&_ol]:my-2 [&_ol]:list-decimal [&_ol]:pl-5",
  "[&_h1]:mb-2 [&_h1]:font-sans [&_h1]:text-[15px] [&_h1]:font-semibold [&_h2]:mb-1 [&_h2]:mt-3 [&_h2]:font-sans [&_h2]:text-[14px] [&_h2]:font-semibold",
  "[&_h3]:mb-1 [&_h3]:mt-2 [&_h3]:font-sans [&_h3]:text-[13px] [&_h3]:font-semibold",
  "[&_blockquote]:border-l-2 [&_blockquote]:border-[#444444] [&_blockquote]:pl-3 [&_blockquote]:text-[#999999]",
  "[&_p]:my-1 [&_p:first-child]:mt-0 [&_p:last-child]:mb-0",
);

export const WorkspaceMarkdownBody = memo(function WorkspaceMarkdownBody({
  text,
  className,
  isStreaming = false,
  allowVisuals = true,
}: {
  text: string;
  className?: string;
  isStreaming?: boolean;
  allowVisuals?: boolean;
}) {
  const components = useMemo(() => visualMarkdownComponents(isStreaming, allowVisuals), [isStreaming, allowVisuals]);
  return (
    <div className={cn(WORKSPACE_MARKDOWN_PROSE_CN, className)}>
      <ReactMarkdown remarkPlugins={[remarkGfm]} components={components}>
        {text}
      </ReactMarkdown>
    </div>
  );
});
