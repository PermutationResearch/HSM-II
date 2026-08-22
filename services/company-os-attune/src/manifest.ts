/**
 * Attunement loading: a directory containing `attunement.json` plus the CSS and JS it names.
 * Everything is read fresh on each load so a file save can be re-applied live.
 */

import { readFile, readdir, stat } from "node:fs/promises";
import path from "node:path";

export interface AttunementMatch {
  /** Attach only to page targets whose URL contains one of these substrings. */
  urlIncludes?: string[];
  /** ...or whose title contains one of these. Empty match object means "every page target". */
  titleIncludes?: string[];
  /** Reject auxiliary page targets whose URL contains one of these substrings. */
  urlExcludes?: string[];
}

export interface AttunementManifest {
  name: string;
  description?: string;
  match?: AttunementMatch;
  styles?: string[];
  scripts?: string[];
  /** False for host-local attunements that never call the Company OS read bridge. */
  requiresCompanyOs?: boolean;
  /**
   * Disable the attached page's Content-Security-Policy. **Defaults to false**, and you almost
   * certainly do not want it: neither injection path depends on it. Scripts go through
   * `Runtime.evaluate`, which is debugger-level and never subject to page CSP, and styles go
   * through `document.adoptedStyleSheets`, which is CSSOM rather than inline content and applies
   * under CSP. `Page.setBypassCSP` also cannot lift CSP on an already-committed document, so it
   * does not rescue an attachment to a loaded window either. Turning it on silently downgrades a
   * third-party app's primary defense against injected content and buys nothing.
   */
  bypassCsp?: boolean;
}

export interface LoadedAttunement {
  manifest: Required<Pick<AttunementManifest, "name" | "bypassCsp">> & AttunementManifest;
  directory: string;
  /** Concatenated CSS in manifest order. */
  css: string;
  /** Concatenated JS in manifest order. */
  js: string;
  /** Absolute paths of every file that contributes, for the watcher. */
  files: string[];
}

const NAME_PATTERN = /^[a-z0-9][a-z0-9-]{1,63}$/;

function assertContained(directory: string, candidate: string): string {
  const resolved = path.resolve(directory, candidate);
  const relative = path.relative(directory, resolved);
  if (relative.startsWith("..") || path.isAbsolute(relative)) {
    throw new Error(`attunement asset "${candidate}" escapes its directory`);
  }
  return resolved;
}

export async function loadAttunement(directory: string): Promise<LoadedAttunement> {
  const manifestPath = path.join(directory, "attunement.json");
  let raw: string;
  try {
    raw = await readFile(manifestPath, "utf8");
  } catch {
    throw new Error(`no attunement.json found in ${directory}`);
  }

  let parsed: AttunementManifest;
  try {
    parsed = JSON.parse(raw) as AttunementManifest;
  } catch (error) {
    throw new Error(`attunement.json in ${directory} is not valid JSON: ${(error as Error).message}`);
  }

  if (!parsed.name || !NAME_PATTERN.test(parsed.name)) {
    throw new Error(
      `attunement.json in ${directory} needs a "name" of lowercase letters, digits and dashes`,
    );
  }

  const files = [manifestPath];
  const cssChunks: string[] = [];
  for (const entry of parsed.styles ?? []) {
    const resolved = assertContained(directory, entry);
    files.push(resolved);
    cssChunks.push(`/* ${entry} */\n${await readFile(resolved, "utf8")}`);
  }

  const jsChunks: string[] = [];
  for (const entry of parsed.scripts ?? []) {
    const resolved = assertContained(directory, entry);
    files.push(resolved);
    jsChunks.push(`//# attunement-source: ${entry}\n${await readFile(resolved, "utf8")}`);
  }

  return {
    manifest: { ...parsed, name: parsed.name, bypassCsp: parsed.bypassCsp === true },
    directory,
    css: cssChunks.join("\n\n"),
    js: jsChunks.join("\n;\n"),
    files,
  };
}

/** True when this attunement wants to attach to the given page target. */
export function matchesTarget(
  manifest: AttunementManifest,
  target: { url?: string; title?: string },
): boolean {
  const match = manifest.match;
  if (!match) return true;
  const url = target.url ?? "";
  const title = target.title ?? "";
  if ((match.urlExcludes ?? []).some((needle) => url.includes(needle))) return false;
  if (!match.urlIncludes?.length && !match.titleIncludes?.length) return true;
  const urlHit = (match.urlIncludes ?? []).some((needle) => url.includes(needle));
  const titleHit = (match.titleIncludes ?? []).some((needle) => title.includes(needle));
  return urlHit || titleHit;
}

/** Resolve an attunement by bare name against a search root, or treat the input as a path. */
export async function resolveAttunementDirectory(nameOrPath: string, searchRoot: string): Promise<string> {
  const direct = path.resolve(nameOrPath);
  if (await isDirectory(direct)) return direct;
  const inRoot = path.join(searchRoot, nameOrPath);
  if (await isDirectory(inRoot)) return inRoot;
  const available = await listAttunements(searchRoot);
  throw new Error(
    `attunement "${nameOrPath}" not found. Available in ${searchRoot}: ${available.join(", ") || "(none)"}`,
  );
}

export async function listAttunements(searchRoot: string): Promise<string[]> {
  try {
    const entries = await readdir(searchRoot, { withFileTypes: true });
    const names: string[] = [];
    for (const entry of entries) {
      if (!entry.isDirectory()) continue;
      if (await fileExists(path.join(searchRoot, entry.name, "attunement.json"))) names.push(entry.name);
    }
    return names.sort();
  } catch {
    return [];
  }
}

async function isDirectory(candidate: string): Promise<boolean> {
  try {
    return (await stat(candidate)).isDirectory();
  } catch {
    return false;
  }
}

async function fileExists(candidate: string): Promise<boolean> {
  try {
    return (await stat(candidate)).isFile();
  } catch {
    return false;
  }
}
