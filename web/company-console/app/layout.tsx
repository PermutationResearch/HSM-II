import type { Metadata } from "next";
import { GeistMono } from "geist/font/mono";
import "@fontsource/instrument-serif/400.css";
import "@fontsource/inter/400.css";
import "@fontsource/inter/500.css";
import "@fontsource/inter/600.css";
import "@fontsource/inter/700.css";
import { Providers } from "./providers";
import "./globals.css";

export const metadata: Metadata = {
  title: "HSM Agent Console",
  description: "Trail, memory, and agent KPIs",
};

/**
 * Editorial typography (dench-inspired):
 * - Serif: Instrument Serif — page titles, display headings, large numerals.
 * - Sans:  Inter — body, UI, controls.
 * - Mono:  Geist Mono — ALL CAPS labels, data, IDs.
 * All three are self-hosted via npm (@fontsource/* + geist) — there is NO
 * build-time or runtime Google Fonts egress (honors the prior local-only policy).
 * Family CSS vars (--font-sans/-serif/-mono) are defined in app/globals.css;
 * Geist Mono's --font-geist-mono is provided by the GeistMono.variable class below.
 * Company OS + console: `/api/company` & `/api/console` → proxies to `HSM_CONSOLE_URL`.
 */
export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en" className={GeistMono.variable}>
      <body className="min-h-screen font-sans antialiased">
        <Providers>{children}</Providers>
      </body>
    </html>
  );
}
