"use client";

import { createContext, useContext, type ComponentType, type ReactNode } from "react";

export type VisualLinkProps = { href: string; className?: string; children: ReactNode };

function PlainLink({ href, className, children }: VisualLinkProps) {
  return (
    <a href={href} className={className}>
      {children}
    </a>
  );
}

// The visual path also renders outside Next (bundled fixtures, other hosts), so
// it must not import next/link itself. The Console app provides its router link.
const VisualLinkContext = createContext<ComponentType<VisualLinkProps>>(PlainLink);

export const VisualLinkProvider = VisualLinkContext.Provider;

export function useVisualLink(): ComponentType<VisualLinkProps> {
  return useContext(VisualLinkContext);
}
