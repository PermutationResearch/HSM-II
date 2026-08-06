#!/usr/bin/env node
/**
 * Read-only inspection of a packaged Electron app's app.asar.
 *
 * This exists to answer one question: what does the host app already render, so an attunement
 * can sit alongside it instead of rebuilding it. It extracts a COPY to a scratch directory and
 * never writes back. The installed application is untouched: no repacking, no patching, so code
 * signing, ASAR integrity checks and auto-update all keep working.
 *
 *   node scripts/inspect-asar.mjs --app /Applications/Claude.app
 *   node scripts/inspect-asar.mjs --app /Applications/Claude.app --search conversation
 *   node scripts/inspect-asar.mjs --app /Applications/Claude.app --search "threadId" --context 90
 */

import { execFile } from "node:child_process";
import { mkdtemp, readdir, readFile, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);

function parseArgs(argv) {
  const flags = {};
  for (let index = 0; index < argv.length; index += 1) {
    if (!argv[index].startsWith("--")) continue;
    const key = argv[index].slice(2);
    const next = argv[index + 1];
    if (next && !next.startsWith("--")) {
      flags[key] = next;
      index += 1;
    } else {
      flags[key] = true;
    }
  }
  return flags;
}

const USAGE = `inspect-asar — read-only look inside a packaged Electron app

  --app <path>        .app bundle or a direct path to app.asar   (required)
  --search <term>     case-insensitive search across extracted JS/TS/HTML/CSS
  --context <n>       characters of context around each hit (default 70)
  --max <n>           maximum hits to print (default 40)
  --out <dir>         extract here instead of a temp directory
  --keep              print the extract path and leave it in place

Nothing is written back to the application bundle.`;

async function fileSize(target) {
  try {
    return (await stat(target)).size;
  } catch {
    return 0;
  }
}

async function walk(root) {
  const found = [];
  async function visit(directory) {
    let entries;
    try {
      entries = await readdir(directory, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const full = path.join(directory, entry.name);
      if (entry.isDirectory()) {
        if (entry.name === "node_modules") continue;
        await visit(full);
      } else if (entry.isFile()) {
        found.push(full);
      }
    }
  }
  await visit(root);
  return found;
}

function formatBytes(bytes) {
  if (bytes > 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)}M`;
  if (bytes > 1024) return `${(bytes / 1024).toFixed(0)}K`;
  return `${bytes}B`;
}

async function main() {
  const flags = parseArgs(process.argv.slice(2));
  if (flags.help || !flags.app) {
    console.log(USAGE);
    process.exitCode = flags.help ? 0 : 1;
    return;
  }

  const appPath = String(flags.app);
  const asarPath = appPath.endsWith(".asar")
    ? appPath
    : path.join(appPath, "Contents", "Resources", "app.asar");
  const size = await fileSize(asarPath);
  if (size === 0) {
    console.error(`no readable app.asar at ${asarPath}`);
    process.exitCode = 1;
    return;
  }

  const outDir = flags.out ? path.resolve(String(flags.out)) : await mkdtemp(path.join(tmpdir(), "asar-inspect-"));
  console.log(`source   ${asarPath} (${formatBytes(size)})`);
  console.log(`extract  ${outDir}`);
  console.log("mode     read-only — the application bundle is never modified\n");

  try {
    await run("npx", ["--yes", "@electron/asar", "extract", asarPath, outDir], {
      maxBuffer: 64 * 1024 * 1024,
    });
  } catch (error) {
    console.error(`extraction failed: ${error.stderr || error.message}`);
    console.error("install the tool first: npm install -g @electron/asar");
    process.exitCode = 1;
    return;
  }

  const files = await walk(outDir);
  const sized = await Promise.all(
    files.map(async (file) => ({ file, size: await fileSize(file) })),
  );

  console.log("largest bundles");
  for (const entry of sized.sort((a, b) => b.size - a.size).slice(0, 12)) {
    console.log(`  ${formatBytes(entry.size).padStart(6)}  ${path.relative(outDir, entry.file)}`);
  }

  if (flags.search) {
    const term = String(flags.search).toLowerCase();
    const contextChars = Number(flags.context ?? 70);
    const maxHits = Number(flags.max ?? 40);
    console.log(`\nhits for "${flags.search}"`);
    let hits = 0;
    for (const { file } of sized) {
      if (hits >= maxHits) break;
      if (!/\.(js|mjs|cjs|jsx|ts|tsx|html|css|json)$/i.test(file)) continue;
      let content;
      try {
        content = await readFile(file, "utf8");
      } catch {
        continue;
      }
      const haystack = content.toLowerCase();
      let index = haystack.indexOf(term);
      while (index !== -1 && hits < maxHits) {
        const start = Math.max(0, index - contextChars);
        const end = Math.min(content.length, index + term.length + contextChars);
        const line = content.slice(0, index).split("\n").length;
        const snippet = content.slice(start, end).replace(/\s+/g, " ");
        console.log(`  ${path.relative(outDir, file)}:${line}\n    …${snippet}…`);
        hits += 1;
        index = haystack.indexOf(term, index + term.length);
      }
    }
    if (hits === 0) console.log("  (no matches — the bundle is minified, try a user-visible string)");
    else if (hits >= maxHits) console.log(`  … stopped at ${maxHits} hits, raise with --max`);
  }

  if (flags.keep || flags.out) {
    console.log(`\nextract kept at ${outDir} — delete it when you are done`);
  } else {
    console.log(`\ntemporary extract at ${outDir} (remove with: rm -rf ${outDir})`);
  }
}

main().catch((error) => {
  console.error(`inspect-asar: ${error?.stack ?? error}`);
  process.exitCode = 1;
});
