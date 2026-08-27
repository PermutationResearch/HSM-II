/**
 * Copies VitePress build output into web_interface/docs/ for the static
 * marketing site (e.g. python3 -m http.server 4242 from web_interface/).
 * Expects VITEPRESS_BASE=/docs/ so URLs resolve under /docs/… on :4242.
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const docsSiteRoot = path.join(__dirname, "..");
const dist = path.join(docsSiteRoot, ".vitepress", "dist");
const target = path.join(docsSiteRoot, "..", "web_interface", "docs");
const webInterfaceRoot = path.resolve(docsSiteRoot, "..", "web_interface");

function assertInside(root, candidate, label) {
  const rel = path.relative(root, candidate);
  if (rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel))) {
    return candidate;
  }
  throw new Error(`${label} escapes ${root}: ${candidate}`);
}

function stripHtmlTrailingSpaces(directory) {
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const entryPath = path.join(directory, entry.name);
    if (entry.isDirectory()) {
      stripHtmlTrailingSpaces(entryPath);
    } else if (entry.isFile() && entry.name.endsWith(".html")) {
      const html = fs.readFileSync(entryPath, "utf8");
      const normalized = html.replace(/[ \t]+$/gm, "");
      if (normalized !== html) {
        fs.writeFileSync(entryPath, normalized);
      }
    }
  }
}

if (!fs.existsSync(dist)) {
  console.error("copy-to-web-interface: missing dist — run vitepress build first (with VITEPRESS_BASE=/docs/).");
  process.exit(1);
}

const safeTarget = assertInside(webInterfaceRoot, path.resolve(target), "copy-to-web-interface target");
fs.rmSync(safeTarget, { recursive: true, force: true });
fs.mkdirSync(path.dirname(safeTarget), { recursive: true });
fs.cpSync(dist, safeTarget, { recursive: true });
stripHtmlTrailingSpaces(safeTarget);
console.log("copy-to-web-interface:", safeTarget);
