"use client";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useEffect, useState, type ReactNode } from "react";
import { applyCodeFontPreferences, readCodeFontPreferences } from "@/app/lib/code-font-preferences";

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

  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}
