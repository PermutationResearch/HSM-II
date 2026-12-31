// Build a public subset, never a filesystem mirror. Blood Web reads only this directory.
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { skillPages } from "./skills.mjs";
import { hsmPages } from "./hsm.mjs";
import { projectPages } from "./project.mjs";

export const digest = (data) => createHash("sha256").update(data).digest("hex");
export const scope = (key, root) => digest(key + "\0" + root);

export function routePath(route) {
  if (route === "/") return "/index";
  if (
    typeof route !== "string" ||
    route.length > 512 ||
    !/^\/(?:guide(?:\/[A-Za-z0-9_-]+)*|flywheel\/[a-z0-9_-]+(?:\.[a-z0-9_-]+)*|skills\/[a-z0-9][a-z0-9_-]{0,95}|checkout|roboomp|handbook)$/.test(
      route,
    ) ||
    /\.(md|html)$/.test(route)
  )
    throw new Error("Invalid knowledge route");
  return route;
}

const escape = (s) =>
  s
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
const label = (text) => text.replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, " ").trim();
const mdLabel = (text) => label(text).replace(/[\\`*_[\]()<>#!|]/g, "\\$&");

// Deliberately no raw HTML, external images, scripts or project-provided links.
function article(markdown) {
  const lines = markdown.split(/\r?\n/);
  let code = false;
  const content = lines.map((line) => {
    if (line.startsWith("```")) {
      code = !code;
      return code ? "<pre><code>" : "</code></pre>";
    }
    if (code) return escape(line) + "\n";
    const h = /^(#{1,4})\s+(.+)/.exec(line);
    if (h) return "<h" + h[1].length + ">" + escape(h[2]) + "</h" + h[1].length + ">";
    return escape(line) + "\n";
  });
  if (code) content.push("</code></pre>");
  return content.join("");
}

export function html(key, page, pages) {
  const base = "/" + key;
  const link = (p) => '<a href="' + base + p.route + '">' + escape(label(p.title)) + "</a>";
  const index = page.route === "/";
  const body = index
    ? "<h1>Project knowledge</h1><ul>" +
      pages.map((p) => "<li>" + link(p) + "<small>" + p.route + "</small></li>").join("") +
      "</ul>"
    : article(page.markdown);
  return `<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="referrer" content="no-referrer">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<title>${escape(label(page.title))} · Blood</title>
<style>
:root{color-scheme:dark;background:#101116;color:#eaeaf2;font:16px/1.6 system-ui}
body{max-width:48rem;margin:auto;padding:2rem 5% 6rem}nav,li{display:flex;flex-wrap:wrap;gap:.75rem;justify-content:space-between;border-bottom:1px solid #30313c;padding:1rem 0}
a{color:#c7bbff;text-underline-offset:.25em}a:hover,a:focus-visible{color:white}
ul{padding:0}small,nav{color:#b1b2c6}small{font-family:monospace}
h1,h2,h3,h4{line-height:1.25;letter-spacing:-.02em;margin:1.5em 0 .6em}
article,pre{white-space:pre-wrap;overflow-wrap:anywhere}pre{background:#1e202a;padding:1rem;border-radius:.6rem}
</style><nav><a href="${base}/">Blood · Knowledge</a><a href="${base + routePath(page.route)}.md">Markdown</a></nav>
<main><article>${body}</article></main></html>`;
}

export function select(options, memo = (_, load) => load()) {
  const { pages, roots } = projectPages({ root: options.root });
  for (const name of ["issueIds", "checkout", "watch"]) {
    if (options[name] === undefined || (name === "issueIds" && !options.issueIds.length)) continue;
    const part = memo(name, () =>
      projectPages({
        root: options.root,
        binDir: options.binDir,
        [name]: options[name],
      }),
    );
    pages.push(...part.pages);
    roots.push(...part.roots.slice(1));
  }
  if (options.docsRoot || options.routes?.length) {
    for (const page of memo("docs", (read) => hsmPages(options.docsRoot, options.routes, read))) {
      // The selected HSM landing page has its own route beside the common index.
      pages.push(page.route === "/" ? { ...page, route: "/handbook" } : page);
    }
  }
  if (options.skillReport || options.slugs?.length) {
    pages.push(...memo("skills", () => skillPages(options.skillReport, options.slugs)));
  }
  if (!pages.length) throw new Error("Select documentation, issues, a checkout or a watched clone");
  const index =
    "# Project knowledge\n\n" +
    pages
      .map((p) => "- [" + mdLabel(p.title) + "](." + p.route + ")  `" + p.route + "`")
      .join("\n") +
    "\n";
  return { pages, roots, index };
}

// The initial folder and subsequent in-memory revisions use the same page
// validation, renderer and public workspace identities. Only changed Markdown
// needs hashing. A revision holds no link to earlier bodies.
export function publication(key, { pages, roots, index }, previous) {
  const catalog = { workspaces: roots.map((root) => scope(key, root)), pages: {} };
  const routes = new Map();
  for (const page of [{ title: "Project knowledge", route: "/", markdown: index }, ...pages]) {
    const { route, markdown } = page;
    routePath(route);
    if (routes.has(route)) throw new Error("Duplicate knowledge route");
    if (Buffer.byteLength(markdown) > 1024 * 1024) throw new Error("Knowledge page exceeds 1 MiB");
    const prior = previous?.routes.get(route);
    const hash = prior?.markdown === markdown ? prior.hash : digest(markdown);
    const same = prior?.hash === hash && prior.title === page.title;
    routes.set(route, same ? prior : { ...page, hash });
    catalog.pages[route] = hash;
  }
  return { key, pages, routes, manifest: JSON.stringify(catalog) };
}

export function snapshot(directory, key, options, revision = publication(key, select(options))) {
  const dir = join(directory, key);
  mkdirSync(dir, { mode: 0o700 });
  function write(name, data) {
    const file = join(dir, name);
    mkdirSync(dirname(file), { recursive: true, mode: 0o700 });
    writeFileSync(file, data, { flag: "wx", mode: 0o600 });
  }
  for (const page of revision.routes.values()) {
    const path = routePath(page.route).slice(1);
    write(path + ".md", page.markdown);
    write(path + ".html", html(revision.key, page, revision.pages));
  }
  write("llms.txt", revision.routes.get("/").markdown);
  write("snapshot.json", revision.manifest);
  return revision.manifest;
}
