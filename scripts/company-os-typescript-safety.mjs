#!/usr/bin/env node

import { readdirSync, readFileSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const requireFromConsole = createRequire(resolve(root, "web/company-console/package.json"));
let ts;
try {
  ts = requireFromConsole("typescript");
} catch (error) {
  throw new Error(
    "Company OS TypeScript safety check requires web/company-console dependencies. Run npm ci in web/company-console first.",
    { cause: error },
  );
}

const sourceRoots = [
  "services",
  "web/company-console",
  "web/company-console-desktop",
  "company-os-sdk/typescript/src",
];
const skippedDirectories = new Set([
  ".git",
  ".next",
  ".turbo",
  "coverage",
  "dist",
  "node_modules",
  "out",
]);
const findings = [];
const sourceFiles = [];
const tsconfigFiles = [];

function collect(directory) {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    if (entry.isSymbolicLink()) continue;
    const absolutePath = resolve(directory, entry.name);
    if (entry.isDirectory()) {
      if (!skippedDirectories.has(entry.name)) collect(absolutePath);
      continue;
    }
    if (!entry.isFile()) continue;
    if (/\.tsx?$/.test(entry.name)) sourceFiles.push(absolutePath);
    if (/^tsconfig(?:\.[^.]+)?\.json$/.test(entry.name)) tsconfigFiles.push(absolutePath);
  }
}

for (const sourceRoot of sourceRoots) {
  const absolutePath = resolve(root, sourceRoot);
  try {
    if (statSync(absolutePath).isDirectory()) collect(absolutePath);
  } catch {
    findings.push(`${sourceRoot}: required TypeScript source directory is missing`);
  }
}

// The SDK's tsconfig is at the package root, beside (not inside) its `src/`
// directory. Keep it in the strictness gate while scanning only authored
// source files from the narrower source root above.
const sdkTsconfig = resolve(root, "company-os-sdk/typescript/tsconfig.json");
try {
  if (statSync(sdkTsconfig).isFile()) tsconfigFiles.push(sdkTsconfig);
} catch {
  findings.push("company-os-sdk/typescript/tsconfig.json: required tsconfig is missing");
}

function location(filePath, sourceFile, position) {
  const { line, character } = sourceFile.getLineAndCharacterOfPosition(position);
  return `${relative(root, filePath)}:${line + 1}:${character + 1}`;
}

for (const filePath of sourceFiles.sort()) {
  const text = readFileSync(filePath, "utf8");
  const scriptKind = filePath.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
  const sourceFile = ts.createSourceFile(filePath, text, ts.ScriptTarget.Latest, true, scriptKind);

  function inspect(node) {
    if (node.kind === ts.SyntaxKind.AnyKeyword) {
      findings.push(`${location(filePath, sourceFile, node.getStart(sourceFile))}: explicit any is prohibited`);
    }
    ts.forEachChild(node, inspect);
  }
  inspect(sourceFile);

  const scanner = ts.createScanner(ts.ScriptTarget.Latest, false, ts.LanguageVariant.Standard, text);
  let token = scanner.scan();
  while (token !== ts.SyntaxKind.EndOfFileToken) {
    if (token === ts.SyntaxKind.SingleLineCommentTrivia || token === ts.SyntaxKind.MultiLineCommentTrivia) {
      const comment = scanner.getTokenText();
      for (const match of comment.matchAll(/@ts-(ignore|nocheck)\b/g)) {
        findings.push(`${location(filePath, sourceFile, scanner.getTokenPos() + match.index)}: @ts-${match[1]} is prohibited`);
      }
      for (const match of comment.matchAll(/@ts-expect-error(?!\s+--\s+\S+)/g)) {
        findings.push(`${location(filePath, sourceFile, scanner.getTokenPos() + match.index)}: @ts-expect-error requires a reason after --`);
      }
    }
    token = scanner.scan();
  }
}

for (const filePath of tsconfigFiles.sort()) {
  const text = readFileSync(filePath, "utf8");
  const parsed = ts.parseConfigFileTextToJson(filePath, text);
  if (parsed.error) {
    findings.push(`${relative(root, filePath)}: could not parse tsconfig`);
    continue;
  }
  if (parsed.config?.compilerOptions?.strict !== true) {
    findings.push(`${relative(root, filePath)}: compilerOptions.strict must be true`);
  }
}

if (findings.length > 0) {
  process.stderr.write(`Company OS TypeScript safety: FAIL (${findings.length} finding(s))\n`);
  for (const finding of findings) process.stderr.write(`- ${finding}\n`);
  process.exitCode = 1;
} else {
  process.stdout.write(
    `Company OS TypeScript safety: PASS (${sourceFiles.length} source files, ${tsconfigFiles.length} strict tsconfigs)\n`,
  );
}
