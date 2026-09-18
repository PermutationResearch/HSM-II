import { defineConfig } from "vitepress";

const GITHUB = "https://github.com/PermutationResearch/HSM-II";
const EDIT = `${GITHUB}/edit/main/docs-site/:path`;

// The documentation UI is a guided product path. The full manifest is still
// published at /guide/reference/ for builders and agents, but it is not a
// useful table of contents for a person trying to understand the product.
const humanSidebarItems = [
  { text: "What Company OS does", link: "/guide/reference/capability-map" },
  { text: "Start here", link: "/guide/reference/company-os-start-here" },
  {
    text: "How a request becomes accountable work",
    link: "/guide/reference/company-os-start-here#what-happens-after-you-press-send",
  },
  {
    text: "Use the desktop app",
    link: "/guide/reference/company-os-start-here#use-the-company-os-desktop-app",
  },
];

const technicalLibraryItem = {
  text: "Technical library (for builders and agents)",
  link: "/guide/reference/",
};

// GitHub Pages project site example: VITEPRESS_BASE=/HSM-II/ npm run build
function vitepressBase(): string {
  const raw = process.env.VITEPRESS_BASE?.trim();
  if (!raw || raw === "/") return "/";
  return raw.endsWith("/") ? raw : `${raw}/`;
}

/** Plain `python -m http.server` has no extensionless URL rewrites; use .html paths for web_interface bundle. */
const webStaticBundle = process.env.VITEPRESS_WEB_BUNDLE === "1";

export default defineConfig({
  base: vitepressBase(),
  // Raw /llm mirrors are copied from public/ for machines. Exclude them from the
  // page graph so the local-search index contains each document only once.
  srcExclude: ["public/llm/**/*.md"],
  // Mirrored docs keep repo-relative links (./foo, ../src/...) that are not VitePress routes.
  // Static /llm/*.md copies are checked as markdown and would also false-positive.
  ignoreDeadLinks: true,
  title: "Company OS / Docs",
  description:
    "Company OS product guides, desktop-app instructions, operator handbook, and technical reference.",
  lang: "en-US",
  cleanUrls: !webStaticBundle,
  lastUpdated: true,
  appearance: false,
  head: [
    ["link", { rel: "preconnect", href: "https://fonts.googleapis.com" }],
    ["link", { rel: "preconnect", href: "https://fonts.gstatic.com", crossorigin: "" }],
    [
      "link",
      {
        href: "https://fonts.googleapis.com/css2?family=IBM+Plex+Mono:ital,wght@0,400;0,500;0,600;0,700;1,400;1,500&display=swap",
        rel: "stylesheet",
      },
    ],
  ],
  themeConfig: {
    logo: undefined,
    nav: [
      { text: "What it does", link: "/guide/reference/capability-map" },
      { text: "Start here", link: "/guide/reference/company-os-start-here" },
      {
        text: "Use the app",
        link: "/guide/reference/company-os-start-here#use-the-company-os-desktop-app",
      },
      { text: "Technical library", link: "/guide/reference/", activeMatch: "^/guide/reference/" },
      { text: "GitHub", link: GITHUB },
    ],
    sidebar: {
      "/guide/reference/": [
        {
          text: "Company OS",
          items: humanSidebarItems,
        },
        {
          text: "Need implementation detail?",
          items: [technicalLibraryItem],
        },
      ],
      "/guide/": [
        {
          text: "Company OS",
          items: [
            { text: "Home", link: "/" },
            ...humanSidebarItems,
          ],
        },
        {
          text: "Need implementation detail?",
          items: [technicalLibraryItem],
        },
        {
          text: "Operators and developers",
          items: [
            { text: "Operator handbook", link: "/guide/operator-handbook" },
          ],
        },
      ],
    },
    socialLinks: [{ icon: "github", link: GITHUB }],
    footer: {
      message: "Company OS documentation — built with VitePress",
      copyright: "See repository LICENSE",
    },
    editLink: {
      pattern: EDIT,
      text: "Edit on GitHub",
    },
    outline: { level: [2, 3] },
    search: { provider: "local" },
  },
});
