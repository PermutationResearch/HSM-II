"use client";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import Link from "next/link";
import { useEffect, useState, type ReactNode } from "react";
import { VisualLinkProvider, type VisualLinkProps } from "@/app/components/console/visual/visual-link";
import { applyCodeFontPreferences, readCodeFontPreferences } from "@/app/lib/code-font-preferences";

function RouterLink(props: VisualLinkProps) {
  return <Link {...props} />;
}

export function Providers({ children }: { children: ReactNode }) {
  const [client] = useState(
    () =>
      new QueryClient({
        defaultOptions: {
          queries: {
            staleTime: 15_000,
            refetchOnWindowFocus: true,
          },
        },
      }),
  );

  useEffect(() => {
    applyCodeFontPreferences(readCodeFontPreferences());
  }, []);

  return (
    <QueryClientProvider client={client}>
      <VisualLinkProvider value={RouterLink}>{children}</VisualLinkProvider>
    </QueryClientProvider>
  );
}
