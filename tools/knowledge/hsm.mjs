// Consume only explicitly requested Markdown from the generated HSM-II route map.
// Never run the site's build or enumerate files from the project.
import { lstatSync, readFileSync, realpathSync } from "node:fs";
import { isAbsolute, join, resolve } from "node:path";

const fileLimit = 1024 * 1024;
const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

function regularText(file) {
  const info = lstatSync(file);
  if (!info.isFile()) throw new Error("Expected a regular HSM documentation file without symlinks");
  if (info.size > fileLimit) throw new Error("HSM documentation file exceeds 1 MiB");
  return utf8.decode(readFileSync(file));
}

export function hsmPages(docsRoot, routes, read = (file, load) => load(file)) {
  if (!Array.isArray(routes) || !routes.length || routes.length > 128) {
    throw new Error("Select 1 to 128 HSM documentation routes");
  }
  if (new Set(routes).size !== routes.length) throw new Error("Duplicate HSM documentation route");
  for (const route of routes) {
    if (typeof route !== "string" || !/^\/(?:guide(?:\/[A-Za-z0-9_-]+)*)?$/.test(route)) {
      throw new Error("Expected a canonical HSM documentation route");
    }
  }
  if (
    typeof docsRoot !== "string" ||
    !isAbsolute(docsRoot) ||
    docsRoot.split("/").includes("..") ||
    realpathSync.native(docsRoot) !== resolve(docsRoot)
  ) {
    throw new Error("Expected a canonical absolute HSM public directory without symlinks");
  }
  const llm = join(docsRoot, "llm");
  if (!lstatSync(llm).isDirectory())
    throw new Error("Expected an HSM llm directory without symlinks");

  const manifest = regularText(join(docsRoot, "route-to-llm.json"));
  let mapping;
  try {
    mapping = JSON.parse(manifest);
  } catch {
    throw new Error("Invalid HSM documentation route map");
  }
  if (!mapping || typeof mapping !== "object" || Array.isArray(mapping)) {
    throw new Error("Invalid HSM documentation route map");
  }

  let bytes = 0;
  return routes.map((route) => {
    const target = mapping[route];
    if (typeof target !== "string" || !/^\/llm\/[A-Za-z0-9_-]+\.md$/.test(target)) {
      throw new Error("Missing or unsafe HSM documentation mapping for " + route);
    }
    const file = join(docsRoot, target);
    const markdown = read(file, regularText);
    bytes += Buffer.byteLength(markdown);
    if (bytes > 8 * fileLimit) throw new Error("Selected HSM documentation exceeds 8 MiB");
    const heading = /^\uFEFF?#[ \t]+([^\r\n]+)/m.exec(markdown)?.[1].trim();
    const title = heading?.slice(0, 160) || (route === "/" ? "HSM-II" : route.split("/").at(-1));
    return { route, title, markdown };
  });
}
