import type { Plugin } from "vite";
import { defineConfig } from "vitepress";

const BASE = "/docs";

/**
 * VitePress `public/llm/*` is served under the site base, e.g. /docs/llm/all.md.
 * Redirect /llm/* → /docs/llm/* so direct links without the base still work in dev & preview.
 */
function llmPublicPathRedirect(): Plugin {
  const redirect = (server: { middlewares: { use: (m: any) => void } }) => {
    server.middlewares.use((req, res, next) => {
      const pathname = req.url?.split("?")[0] ?? "";
      if (pathname.startsWith("/llm/") && !pathname.startsWith(`${BASE}/`)) {
        res.writeHead(302, { Location: `${BASE}${pathname}` });
        res.end();
        return;
      }
      next();
    });
  };
  return {
    name: "sentinel-llm-path-redirect",
    enforce: "pre",
    configureServer: redirect,
    configurePreviewServer: redirect,
  };
}

export default defineConfig({
  base: `${BASE}/`,
  // Public Markdown exports are copied assets, not VitePress source pages.
  srcExclude: ["public/**"],
  vite: {
    plugins: [llmPublicPathRedirect()],
  },
  outDir: "../sentinel-website/docs",
  title: "Sentinel Docs",
  description:
    "Verified agent and tool outcomes, evidence confidence, and explainable review alongside your existing infrastructure.",
  lang: "en-US",
  cleanUrls: true,
  lastUpdated: true,
  appearance: false,
  head: [
    ["link", { rel: "preconnect", href: "https://fonts.googleapis.com" }],
    ["link", { rel: "preconnect", href: "https://fonts.gstatic.com", crossorigin: "" }],
    [
      "link",
      {
        href: "https://fonts.googleapis.com/css2?family=Instrument+Serif:ital@0;1&family=Inter:ital,opsz,wght@0,14..32,400;0,14..32,500;0,14..32,600;0,14..32,700;1,14..32,400&family=Space+Grotesk:wght@400;500;600;700&display=swap",
        rel: "stylesheet",
      },
    ],
  ],
  themeConfig: {
    logo: "/logo.png",
    siteTitle:
      '<span class="sn-site-brand"><span class="sn-site-brackets">[ SENTINEL ]</span></span>',
    nav: [
      { text: "Guide", link: "/guide/", activeMatch: "^/guide/" },
      { text: "API Reference", link: "/guide/reference/", activeMatch: "^/guide/reference/" },
      { text: "Pilot guide", link: "/guide/" },
    ],
    sidebar: {
      "/guide/reference/": [
        {
          text: "API Reference",
          items: [
            { text: "Overview", link: "/guide/reference/" },
            { text: "Score endpoint", link: "/guide/reference/score" },
            { text: "Review recommendations", link: "/guide/reference/trust-tiers" },
            { text: "Webhook availability", link: "/guide/reference/webhooks" },
            { text: "Error codes", link: "/guide/reference/errors" },
          ],
        },
      ],
      "/guide/": [
        {
          text: "Getting started",
          items: [
            { text: "Introduction", link: "/guide/" },
            { text: "Quickstart", link: "/guide/quickstart" },
            { text: "Authentication", link: "/guide/authentication" },
          ],
        },
        {
          text: "Core concepts",
          items: [
            { text: "Reputation API", link: "/guide/reputation-api" },
            { text: "Trust scores", link: "/guide/trust-scores" },
            { text: "Pricing research", link: "/guide/dynamic-pricing" },
            { text: "Entity reputation", link: "/guide/entity-reputation" },
          ],
        },
        {
          text: "Benchmarks",
          items: [
            { text: "Pilot measurements", link: "/guide/benchmarks" },
          ],
        },
        {
          text: "API Reference",
          items: [
            { text: "Overview", link: "/guide/reference/" },
            { text: "Score endpoint", link: "/guide/reference/score" },
            { text: "Review recommendations", link: "/guide/reference/trust-tiers" },
            { text: "Webhook availability", link: "/guide/reference/webhooks" },
            { text: "Error codes", link: "/guide/reference/errors" },
          ],
        },
      ],
    },
    footer: false,
    outline: { level: [2, 3] },
    search: { provider: "local" },
  },
});
