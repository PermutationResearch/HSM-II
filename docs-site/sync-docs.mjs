/**
 * Syncs markdown from ../docs into this site:
 * - guide/operator-handbook.md — operator guide (VitePress + frontmatter)
 * - guide/reference/*.md — same specs as browsable pages
 * - public/llm/*.md — identical bytes for LLM fetch / curl (no frontmatter)
 * - guide/reference/index.md — auto index of reference pages
 * - public/route-to-llm.json — route.path → /llm/*.md for Copy page (MD)
 * - public/llm/docs-site-*.md — site-only pages (home, guide index, ref index) without frontmatter
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync } from "node:child_process";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.join(__dirname, "..");
const manifest = JSON.parse(fs.readFileSync(path.join(__dirname, "sync-manifest.json"), "utf8"));
const { githubRepo, defaultBranch, entries: manifestEntries, groups = [] } = manifest;
// This is the reader-facing map of the full product catalog. Keep the source
// in `docs/company-os/`, while the manifest remains the technical reference set.
// `optional: true` entries are skipped (with a warning) when their source is not in this checkout yet.
const presentManifestEntries = manifestEntries.filter((ent) => {
  if (!ent.optional || fs.existsSync(path.join(ROOT, ent.repoPath))) return true;
  console.warn(`sync-docs: skipping optional ${ent.slug}: ${ent.repoPath} not found`);
  return false;
});
const entries = [
  {
    repoPath: "docs/company-os/CAPABILITY_MAP.md",
    slug: "capability-map",
    publicFile: "CAPABILITY_MAP.md",
    sidebarLabel: "What Company OS can do",
    group: "start",
  },
  ...presentManifestEntries,
];
const EDIT_BASE = `https://github.com/${githubRepo}/edit/${defaultBranch}`;
const BLOB_BASE = `https://github.com/${githubRepo}/blob/${defaultBranch}`;
// VitePress rewrites markdown links ending in .md to .html, so raw /llm/*.md links are written as HTML anchors with the site base.
const SITE_BASE = (() => {
  const raw = (process.env.VITEPRESS_BASE || "/").trim() || "/";
  return `${raw.startsWith("/") ? "" : "/"}${raw}${raw.endsWith("/") ? "" : "/"}`;
})();
const llmLink = (file) => `<a href="${SITE_BASE}llm/${file}" target="_self"><code>/llm/${file}</code></a>`;
const groupIds = new Set(groups.map((g) => g.id));
for (const ent of entries) {
  if (groups.length && !groupIds.has(ent.group)) throw new Error(`sync-docs: ${ent.slug || ent.repoPath} has unknown group: ${ent.group}`);
}
// repo path -> site route, so links between published docs stay inside the site.
const routeByRepoPath = new Map(entries.map((ent) => [ent.repoPath, ent.handbook ? "/guide/operator-handbook" : `/guide/reference/${ent.slug}`]));

// Markdown is compiled through Vue, so a placeholder such as <customer> outside code would read as an unclosed tag.
const HTML_TAGS = new Set("a b br code details div em hr i img kbd li ol p picture pre source span strong sub summary sup table tbody td th thead tr ul video".split(" "));
function escapePlaceholders(text) {
  return text
    .split(/(`[^`]*`)/)
    .map((part, i) => (i % 2 ? part : part.replace(/<(\/?)([A-Za-z][\w:-]*)([^>]*)>/g, (whole, slash, name, rest) => {
      if (HTML_TAGS.has(name.toLowerCase()) || /^(?:https?|mailto):/i.test(name + rest)) return whole;
      return `&lt;${slash}${name}${rest}&gt;`;
    })))
    .join("");
}

/** Rewrite repo-relative markdown links: published docs -> site routes, everything else -> GitHub. Code fences are left alone. */
function rewriteLinks(md, repoPath) {
  const baseDir = path.posix.dirname(repoPath);
  let inFence = false;
  return md
    .split("\n")
    .map((line) => {
      if (/^\s*(```|~~~)/.test(line)) { inFence = !inFence; return line; }
      if (inFence) return line;
      return escapePlaceholders(line).replace(/\]\(([^)\s]+)\)/g, (whole, target) => {
        if (/^(?:[a-z]+:|#|\/)/i.test(target)) return whole;
        const [file, hash = ""] = target.split("#");
        if (!file) return whole;
        const resolved = path.posix.normalize(path.posix.join(baseDir, file));
        if (resolved.startsWith("..")) return whole;
        const route = routeByRepoPath.get(resolved);
        const anchor = hash ? `#${hash}` : "";
        return route ? `](${route}${anchor})` : `](${BLOB_BASE}/${resolved}${anchor})`;
      });
    })
    .join("\n");
}

function lastChanged(repoPath) {
  try {
    return execFileSync("git", ["log", "-1", "--format=%ad", "--date=short", "--", repoPath], { cwd: ROOT, encoding: "utf8" }).trim() || "unknown";
  } catch {
    return "unknown";
  }
}

function researchBanner(repoPath) {
  return `::: warning Research and earlier design
Last changed ${lastChanged(repoPath)}. This page records research, planning, or an earlier architecture and may not describe the current product. For current behaviour, start at [Start here](/guide/reference/company-os-start-here).
:::

`;
}

function assertInside(root, candidate, label) {
  const rel = path.relative(root, candidate);
  if (rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel))) {
    return candidate;
  }
  throw new Error(`sync-docs: ${label} escapes ${root}: ${candidate}`);
}

function safeRelativePath(value, label) {
  const raw = String(value || "");
  if (!raw || path.isAbsolute(raw) || raw.split(/[\\/]+/).includes("..")) {
    throw new Error(`sync-docs: invalid ${label}: ${raw}`);
  }
  return raw.split(/[\\/]+/);
}

function readRepoFile(repoPath) {
  const abs = assertInside(ROOT, path.resolve(ROOT, ...safeRelativePath(repoPath, "repoPath")), "repoPath");
  if (!fs.existsSync(abs)) {
    console.error("sync-docs: missing", abs);
    process.exit(1);
  }
  return fs.readFileSync(abs, "utf8");
}

function extractTitle(md) {
  const m = md.match(/^#\s+(.+)$/m);
  return m ? m[1].trim().replace(/\*\*/g, "") : "Untitled";
}

function stripFrontmatter(md) {
  if (!md.startsWith("---")) return md;
  const lines = md.split("\n");
  if (lines[0] !== "---") return md;
  let i = 1;
  while (i < lines.length && lines[i] !== "---") i += 1;
  if (i >= lines.length) return md;
  return lines.slice(i + 1).join("\n").replace(/^\n+/, "");
}

function copySiteMd(relFromDocsSite, publicName) {
  const abs = assertInside(__dirname, path.resolve(__dirname, ...safeRelativePath(relFromDocsSite, "site markdown path")), "site markdown path");
  const raw = fs.readFileSync(abs, "utf8");
  const dst = assertInside(publicLlm, path.resolve(publicLlm, ...safeRelativePath(publicName, "publicFile")), "publicFile");
  fs.writeFileSync(dst, stripFrontmatter(raw), "utf8");
  console.log("sync-docs: public/llm/", publicName);
}

function frontmatter({ title, editPath }) {
  const editPattern = `${EDIT_BASE}/${editPath}`;
  return `---
title: ${JSON.stringify(title)}
outline: deep
editLink:
  pattern: ${JSON.stringify(editPattern)}
---

`;
}

const guideDir = path.join(__dirname, "guide");
const refDir = path.join(guideDir, "reference");
const publicLlm = path.join(__dirname, "public", "llm");

fs.mkdirSync(refDir, { recursive: true });
fs.mkdirSync(publicLlm, { recursive: true });

const refRows = [];

for (const ent of entries) {
  const slug = String(ent.slug || "");
  if (!/^[a-z0-9][a-z0-9-]*$/.test(slug)) {
    throw new Error(`sync-docs: invalid slug: ${slug}`);
  }
  const body = readRepoFile(ent.repoPath);
  const title = (ent.title && String(ent.title).trim()) || extractTitle(body);
  const fm = frontmatter({ title, editPath: ent.repoPath });

  const publicFilePath = assertInside(publicLlm, path.resolve(publicLlm, ...safeRelativePath(ent.publicFile, "publicFile")), "publicFile");
  fs.writeFileSync(publicFilePath, body, "utf8");
  console.log("sync-docs: public/llm/", ent.publicFile);

  const page = (ent.group === "research" ? researchBanner(ent.repoPath) : "") + rewriteLinks(body, ent.repoPath);
  if (ent.handbook) {
    const dst = path.join(guideDir, "operator-handbook.md");
    fs.writeFileSync(dst, fm + page, "utf8");
    console.log("sync-docs:", dst);
  } else {
    const dst = path.join(refDir, `${slug}.md`);
    fs.writeFileSync(dst, fm + page, "utf8");
    console.log("sync-docs:", dst);
    refRows.push({
      label: ent.sidebarLabel || title,
      browse: `/guide/reference/${slug}`,
      llm: `/llm/${ent.publicFile}`,
      repoPath: ent.repoPath,
      group: ent.group,
    });
  }
}


// ---- Generated pages: built from the same data as the website, so they cannot drift. ----
const generated = [];
function writeGenerated({ slug, publicFile, title, label, group, md, sources, after }) {
  const note = `> Generated from ${sources.map((src) => `[\`${src}\`](${BLOB_BASE}/${src})`).join(" and ")} by \`docs-site/sync-docs.mjs\`. Edit the data there, not this page.\n\n`;
  fs.writeFileSync(path.join(publicLlm, publicFile), md, "utf8");
  fs.writeFileSync(path.join(refDir, `${slug}.md`), `---\ntitle: ${JSON.stringify(title)}\noutline: deep\neditLink: false\n---\n\n${md.replace(/\n/, `\n\n${note}`)}`, "utf8");
  refRows.push({ label, browse: `/guide/reference/${slug}`, llm: `/llm/${publicFile}`, repoPath: sources[0], group });
  generated.push({ slug, publicFile, after });
  console.log("sync-docs: generated", slug);
}
const mdCell = (v) => String(v ?? "").replace(/\|/g, "\\|").replace(/\n/g, " ");

{
  const pages = JSON.parse(readRepoFile("web_interface/company-os-site/pages.json"));
  const pr = pages.pricing;
  const lines = [`# Pricing and credits`, "", pr.lede, "", `::: warning Preview pricing`, pr.preview, `:::`, ""];
  lines.push(`Annual billing: ${pr.billing.save.toLowerCase()} compared with monthly.`, "");
  for (const tier of pr.tiers) {
    lines.push(`## ${tier.name}`, "", `${tier.subline}.${tier.cta.available === false ? " Not yet available to buy." : ""}`, "");
    lines.push("| Plan | Price | Credits |", "|---|---|---|");
    for (const v of tier.variants) lines.push(`| ${mdCell(v.label)} | ${v.monthly ? `$${v.monthly}${mdCell(v.unit)}` : "Free"} | ${mdCell(v.credits)} |`);
    lines.push("", `**${tier.includesLabel}**`, "", ...tier.features.map((f) => `- ${f}`), "");
  }
  lines.push("## Questions", "");
  for (const f of pr.faq) lines.push(`### ${f.q}`, "", f.a, "");
  writeGenerated({ slug: "pricing-and-credits", publicFile: "PRICING_AND_CREDITS.md", title: "Pricing and credits", label: "Pricing and credits", group: "start", md: lines.join("\n"), sources: ["web_interface/company-os-site/pages.json"], after: "company-os-agent-chat-launch" });
}

{
  const lib = JSON.parse(readRepoFile("config/company-os-task-templates.v1.json"));
  const labels = JSON.parse(readRepoFile("web_interface/company-os-site/pages.json")).templates;
  const lines = [`# Task templates`, "", `${lib.templates.length} templates. ${labels.lede}`, ""];
  lines.push("## How Company OS runs a template", "", "| Effect class | What it means |", "|---|---|");
  for (const [k, v] of Object.entries(labels.effectLabels)) lines.push(`| \`${k}\` | ${mdCell(v)} |`);
  lines.push("", "Every run records a receipt. Templates marked as scheduled can be saved as a workflow that runs on that schedule.", "");
  for (const cat of lib.categories) {
    const items = lib.templates.filter((t) => t.category === cat.id);
    if (!items.length) continue;
    lines.push(`## ${cat.label}`, "", "| Template | What it does | Schedule | Works with | Effect | Approvals |", "|---|---|---|---|---|---|");
    for (const t of items) {
      lines.push(`| **${mdCell(t.title)}**<br>\`${t.id}\` | ${mdCell(t.tagline)} | ${mdCell(t.schedule_label || "On demand")} | ${mdCell((t.works_with || []).join(", "))} | \`${t.effect_class}\` | ${mdCell((t.required_approvals || []).join(", ") || "None")} |`);
    }
    lines.push("");
  }
  const packs = Object.entries(labels.packLabels).map(([id, label]) => `\`${id}\` (${label})`).join(", ");
  lines.push("## Packs", "", `Templates belong to one or more company packs: ${packs}.`, "");
  writeGenerated({ slug: "templates", publicFile: "TASK_TEMPLATES.md", title: "Task templates", label: "Task templates", group: "use", md: lines.join("\n"), sources: ["config/company-os-task-templates.v1.json", "web_interface/company-os-site/pages.json"], after: "approvals-and-receipts" });
}

// ---- Sidebar data for .vitepress/config.mts (generated next to the pages it lists). ----
{
  const order = new Map(entries.map((ent, i) => [ent.slug || "operator-handbook", i]));
  const sidebar = groups.map((g) => ({
    text: g.label,
    collapsed: g.id === "research" || g.id === "reference",
    items: [
      ...entries
        .filter((ent) => ent.group === g.id)
        .map((ent) => ({ text: ent.sidebarLabel || ent.title || ent.slug, link: ent.handbook ? "/guide/operator-handbook" : `/guide/reference/${ent.slug}`, order: order.get(ent.slug || "operator-handbook") })),
      ...generated
        .filter((x) => refRows.some((r) => r.group === g.id && r.browse.endsWith(`/${x.slug}`)))
        .map((x) => ({ text: refRows.find((r) => r.browse.endsWith(`/${x.slug}`)).label, link: `/guide/reference/${x.slug}`, order: (order.get(x.after) ?? 999) + 0.5 })),
    ]
      .sort((a, b) => a.order - b.order)
      .map(({ text, link }) => ({ text, link })),
  }));
  fs.writeFileSync(path.join(refDir, "sidebar.json"), JSON.stringify(sidebar, null, 2), "utf8");
  console.log("sync-docs: guide/reference/sidebar.json");
}

const indexLines = [
  "# Technical library",
  "",
  "This is the repository-synced technical record for Company OS. It is for builders, operators, and coding agents who need implementation detail, contracts, or exact evidence boundaries.",
  "",
  "If you are trying to understand the product, start with [What Company OS does](/guide/reference/capability-map).",
  "",
  "For coding agents, use the **LLM markdown** URLs (`/llm/*.md`) — the same bytes as the repository files, served as plain text from this site.",
  "",
];
for (const g of groups.length ? groups : [{ id: undefined, label: "Documents" }]) {
  const rows = refRows.filter((r) => r.group === g.id);
  if (!rows.length) continue;
  indexLines.push(`## ${g.label}`, "", "| Document | Browse | Markdown for LLM |", "|----------|--------|------------------|");
  for (const r of rows) indexLines.push(`| ${r.label} | [Open](${r.browse}) | ${llmLink(r.llm.replace(/^\/llm\//, ""))} |`);
  indexLines.push("");
}
indexLines.push("");
indexLines.push(`The full **operator handbook** (includes the document hub) lives at [Operator handbook](/guide/operator-handbook) and as markdown at ${llmLink("HSM_II_COMPANY_OS_OPERATOR_GUIDE.md")}.`);
indexLines.push("");

const indexPath = path.join(refDir, "index.md");
fs.writeFileSync(
  indexPath,
  `---
title: Technical library
outline: deep
editLink: false
---

${indexLines.join("\n")}`,
  "utf8",
);
console.log("sync-docs:", indexPath);

copySiteMd("index.md", "docs-site-home.md");
copySiteMd("guide/index.md", "docs-site-guide.md");
const refIndexBody = stripFrontmatter(fs.readFileSync(indexPath, "utf8"));
fs.writeFileSync(path.join(publicLlm, "guide-reference-index.md"), refIndexBody, "utf8");
console.log("sync-docs: public/llm/guide-reference-index.md");

function addRoutes(map, paths, llmUrl) {
  for (const p of paths) {
    map[p] = llmUrl;
  }
}

const routeToLlm = {};
addRoutes(routeToLlm, ["/", "/index.html"], "/llm/docs-site-home.md");
addRoutes(routeToLlm, ["/guide", "/guide/", "/guide/index.html"], "/llm/docs-site-guide.md");
addRoutes(routeToLlm, ["/guide/operator-handbook", "/guide/operator-handbook/", "/guide/operator-handbook.html"], "/llm/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md");

for (const ent of entries) {
  if (ent.handbook) continue;
  const slug = String(ent.slug || "");
  const llm = `/llm/${ent.publicFile}`;
  addRoutes(routeToLlm, [`/guide/reference/${slug}`, `/guide/reference/${slug}.html`], llm);
}

for (const g of generated) addRoutes(routeToLlm, [`/guide/reference/${g.slug}`, `/guide/reference/${g.slug}.html`], `/llm/${g.publicFile}`);
addRoutes(routeToLlm, ["/guide/reference", "/guide/reference/", "/guide/reference/index.html"], "/llm/guide-reference-index.md");

const publicDir = path.join(__dirname, "public");
fs.mkdirSync(publicDir, { recursive: true });
fs.writeFileSync(path.join(publicDir, "route-to-llm.json"), JSON.stringify(routeToLlm, null, 2), "utf8");
console.log("sync-docs: public/route-to-llm.json");
