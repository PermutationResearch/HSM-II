#!/usr/bin/env node

import { createHash } from "node:crypto";
import {
  cpSync,
  constants,
  copyFileSync,
  existsSync,
  mkdirSync,
  linkSync,
  lstatSync,
  readlinkSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const scriptDir = dirname(fileURLToPath(import.meta.url));
const consoleRoot = resolve(scriptDir, "..");
const repositoryRoot = resolve(consoleRoot, "..", "..");

function normalized(path) {
  return path.split(sep).join("/");
}

function sha256(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

// Several dependencies can point at the same package through directory
// symlinks. Keep every logical name in the manifest, but hash its underlying
// file only once while building it. Verification rereads every path.
function manifestFiles(root) {
  const files = [];
  const hashes = new Map();
  function visit(directory) {
    for (const name of readdirSync(directory).sort()) {
      const file = join(directory, name);
      const path = normalized(relative(root, file));
      if (path === "manifest.json") continue;
      const metadata = statSync(file, { bigint: true });
      if (metadata.isDirectory()) {
        visit(file);
      } else if (metadata.isFile()) {
        const id = `${metadata.dev}:${metadata.ino}`;
        if (!hashes.has(id)) hashes.set(id, sha256(file));
        files.push({ path, bytes: Number(metadata.size), sha256: hashes.get(id) });
      }
    }
  }
  visit(root);
  return files;
}

function materializeTree(source, destination) {
  mkdirSync(destination, { recursive: true });
  for (const name of readdirSync(source).sort()) {
    const from = join(source, name);
    const to = join(destination, name);
    const metadata = lstatSync(from);
    if (metadata.isDirectory()) {
      materializeTree(from, to);
    } else if (metadata.isSymbolicLink()) {
      symlinkSync(readlinkSync(from), to);
    } else if (metadata.isFile()) {
      try {
        // Prefer a real copy-on-write clone, preserving artifact independence
        // without duplicating data blocks where the filesystem supports it.
        copyFileSync(from, to, constants.COPYFILE_FICLONE);
      } catch (error) {
        const code = error instanceof Error && "code" in error ? error.code : undefined;
        if (!["ENOTSUP", "EINVAL", "ENOSYS", "EXDEV", "ENOSPC"].includes(code)) throw error;
        try {
          copyFileSync(from, to);
        } catch (copyError) {
          const copyCode =
            copyError instanceof Error && "code" in copyError ? copyError.code : undefined;
          if (copyCode !== "ENOSPC") throw copyError;
          // Last-resort local materialization for disk-constrained builders.
          // It remains a complete directory entry: deleting either tree keeps
          // the other alive, and the manifest detects any later shared-inode
          // mutation before distribution.
          linkSync(from, to);
        }
      }
    }
  }
}

function checkedOutputPath(outputDir) {
  const absolute = resolve(outputDir);
  if (
    absolute === "/" ||
    repositoryRoot === absolute ||
    repositoryRoot.startsWith(`${absolute}${sep}`)
  ) {
    throw new Error(`refusing unsafe OSS package output path: ${absolute}`);
  }
  return absolute;
}

export function packageOssSurface({ standaloneDir, outputDir, licensePath, version, sourceUrl }) {
  const source = resolve(standaloneDir);
  const output = checkedOutputPath(outputDir);
  if (source === output || source.startsWith(`${output}${sep}`)) {
    throw new Error(`refusing OSS package output path that contains its source: ${output}`);
  }
  const entrypoint = join(source, "server.js");
  if (!existsSync(entrypoint)) {
    throw new Error(`standalone Company Console is missing ${entrypoint}; run npm run build first`);
  }
  if (!existsSync(join(source, ".next", "static"))) {
    throw new Error("standalone Company Console is missing .next/static browser assets");
  }
  if (!existsSync(licensePath)) throw new Error(`OSS license is missing: ${licensePath}`);

  rmSync(output, { recursive: true, force: true });
  mkdirSync(output, { recursive: true });
  materializeTree(source, output);
  cpSync(licensePath, join(output, "LICENSE"));
  writeFileSync(
    join(output, "README.md"),
    `# Company OS Console OSS surface\n\n` +
      `This is the browser-facing Company Console standalone package. It does not claim a signed ` +
      `or notarized desktop release.\n\n` +
      `Run with Node.js 20 or newer:\n\n` +
      `\`\`\`sh\nHOST=127.0.0.1 PORT=3050 node server.js\n\`\`\`\n\n` +
      `Then open http://127.0.0.1:3050/. The Company OS API is configured separately.\n`,
    "utf8",
  );

  const files = manifestFiles(output);
  const manifest = {
    schema: "hsm.company_os_oss_surface.v1",
    name: "Company OS Console",
    version,
    surface: "browser",
    entrypoint: "server.js",
    runtime: "node >=20",
    license: "Apache-2.0",
    source: sourceUrl,
    files,
  };
  writeFileSync(join(output, "manifest.json"), `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
  return manifest;
}

export function verifyOssSurface(outputDir) {
  const output = resolve(outputDir);
  const manifest = JSON.parse(readFileSync(join(output, "manifest.json"), "utf8"));
  const mismatches = [];
  for (const file of manifest.files ?? []) {
    const path = join(output, file.path);
    if (!existsSync(path) || statSync(path).size !== file.bytes || sha256(path) !== file.sha256) {
      mismatches.push(file.path);
    }
  }
  return { ok: mismatches.length === 0, mismatches, manifest };
}

function packageMetadata() {
  return JSON.parse(readFileSync(join(consoleRoot, "package.json"), "utf8"));
}

function runCli() {
  const mode = process.argv[2] ?? "package";
  const outputDir = resolve(process.argv[3] ?? join(consoleRoot, "dist", "company-os-console-oss"));
  if (mode === "verify") {
    const result = verifyOssSurface(outputDir);
    if (!result.ok) {
      console.error(`Company OS OSS surface verification failed: ${result.mismatches.join(", ")}`);
      process.exitCode = 1;
      return;
    }
    console.log(`Company OS OSS surface verified (${result.manifest.files.length} files)`);
    return;
  }
  if (mode !== "package") throw new Error(`unknown mode: ${mode}`);
  const metadata = packageMetadata();
  const manifest = packageOssSurface({
    standaloneDir: join(consoleRoot, ".next", "standalone"),
    outputDir,
    licensePath: join(repositoryRoot, "LICENSE"),
    version: metadata.version ?? "0.0.0",
    sourceUrl: "https://github.com/PermutationResearch/HSM-II",
  });
  console.log(
    `Company OS OSS browser surface packaged at ${outputDir} (${manifest.files.length} files)`,
  );
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  runCli();
}
