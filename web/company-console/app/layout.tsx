import type { Metadata } from "next";
import { GeistMono } from "geist/font/mono";
import { GeistSans } from "geist/font/sans";
import "@fontsource/instrument-serif/400.css";
import "@xyflow/react/dist/style.css";
import { Providers } from "./providers";
import "./globals.css";

export const metadata: Metadata = {
  title: "Company OS",
  description: "A company-aware operating layer for useful, governed work",
};

const suppressWalletExtensionNoise = `
(() => {
  const isWalletEthereumCollision = (event) => {
    const message = String(event?.message || event?.reason?.message || event?.error?.message || "");
    const source = String(event?.filename || event?.reason?.stack || event?.error?.stack || "");
    return message.includes("Cannot redefine property: ethereum") &&
      (source.includes("chrome-extension://") || source.includes("moz-extension://") || source.includes("evmAsk.js"));
  };

  window.addEventListener("error", (event) => {
    if (!isWalletEthereumCollision(event)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
  }, true);

  window.addEventListener("unhandledrejection", (event) => {
    if (!isWalletEthereumCollision(event)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
  }, true);
})();
`;

/**
 * Typography (Company OS, Marina-led):
 * - Sans:  Geist Sans — all UI, body, controls, page titles.
 * - Mono:  Geist Mono — KPIs, numbers, IDs, code.
 * - Serif: Instrument Serif — kept only for the few display headings that use it.
 * All are self-hosted via npm (geist + @fontsource) — there is NO build-time or
 * runtime Google Fonts egress (honors the prior local-only policy).
 * Family CSS vars (--font-sans/-serif/-mono) are defined in app/globals.css;
 * --font-geist-sans/--font-geist-mono come from the GeistSans/GeistMono.variable classes below.
 * Company OS + console: `/api/company` & `/api/console` → proxies to `HSM_CONSOLE_URL`.
 */
export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en" className={`${GeistSans.variable} ${GeistMono.variable}`}>
      <body className="min-h-screen font-sans antialiased">
        {process.env.NODE_ENV === "development" ? (
          <script dangerouslySetInnerHTML={{ __html: suppressWalletExtensionNoise }} />
        ) : null}
        <Providers>{children}</Providers>
      </body>
    </html>
  );
}
