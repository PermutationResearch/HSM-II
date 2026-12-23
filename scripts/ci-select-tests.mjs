#!/usr/bin/env node
// Experimental PR feedback only. No workflow may replace its required full
// main/merge-queue gate with this selector's output.
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { builtinModules, createRequire } from "node:module";
import { dirname, isAbsolute, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const defaultRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const require = createRequire(new URL("../web/company-console/package.json", import.meta.url));
const sourceFile = /\.[cm]?[jt]sx?$/;
const testFile = /\.(?:test|spec)\.[cm]?[jt]sx?$/;
const excluded =
  /^(?:vendor|third_party|node_modules|fixtures)\/|(?:^|\/)(?:node_modules|dist|build|fixtures)\/|^docs\/company-os\/evidence\//;
const nonImported =
  /(?:^|\/)(?:[^/]*lock[^/]*|[^/]*config[^/]*|package\.json|AGENTS\.md|CLAUDE\.md|[^/]*fixture[^/]*|generated|__generated__|migrations?)(?:\/|$)|^\.github\/|^company-os-sdk(?:\/|$)|\.d\.[cm]?ts$/i;
const implicitSetup = /(?:^|\/)(?:[^/]*(?:setup|teardown|polyfill)[^/]*|global\.[^/]+)$/i;
const runnerConfig =
  /(?:^|\/)(?:(?:vitest|vite|jest|playwright|cypress|ava|mocha)\.config\.[^/]+|bunfig\.toml|\.mocharc[^/]*)$/i;
const knownSource = /^(?:src|scripts|tests|web|services|crates)\//;
const builtins = new Set(builtinModules.map((name) => name.replace(/^node:/, "")));
const nonImportModules = new Set(["fs", "fs/promises", "child_process", "vm", "module"]);
const env = Object.fromEntries(
  Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")),
);

function git(root, args) {
  const child = spawnSync("git", args, {
    cwd: root,
    env,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  });
  if (child.error) throw child.error;
  if (child.status !== 0) throw new Error(child.stderr.trim() || "Git discovery failed");
  return child.stdout;
}

function options(args) {
  const result = {
    root: defaultRoot,
    base: "origin/main",
    event: process.env.GITHUB_EVENT_NAME ?? "local",
  };
  for (let i = 0; i < args.length; i += 2) {
    const key = {
      "--root": "root",
      "--base": "base",
      "--event": "event",
      "--changed-file": "manifest",
    }[args[i]];
    if (!key || !args[i + 1]) throw new Error(`unknown option or missing value: ${args[i]}`);
    result[key] = args[i + 1];
  }
  result.root = resolve(result.root);
  return result;
}

function diff(root, base) {
  const commit = git(root, [
    "rev-parse",
    "--verify",
    "--end-of-options",
    `${base}^{commit}`,
  ]).trim();
  const fields = git(root, ["diff", "--name-status", "-z", "--find-renames", commit, "--"]).split(
    "\0",
  );
  const entries = [];
  for (let i = 0; i < fields.length && fields[i];) {
    const status = fields[i++];
    const path = fields[i++];
    if (/^[RC]/.test(status)) entries.push({ status, previous: path, path: fields[i++] });
    else entries.push({ status, path });
  }
  return { base: commit, entries };
}

function select(opts) {
  const actual = diff(opts.root, opts.base);
  const changed = actual.entries
    .flatMap(({ path, previous }) => (previous ? [previous, path] : [path]))
    .sort();
  if (opts.manifest) {
    const supplied = JSON.parse(readFileSync(opts.manifest, "utf8"));
    if (
      !Array.isArray(supplied) ||
      supplied.some((path) => typeof path !== "string") ||
      JSON.stringify([...supplied].sort()) !== JSON.stringify(changed)
    ) {
      throw new Error(
        "supplied change manifest differs from the actual Git diff; refusing hidden changes",
      );
    }
  }
  const result = { mode: "full", tests: [], reason: "", diff: { ...actual, paths: changed } };
  const full = (reason) => ({ ...result, reason });
  if (opts.event !== "pull_request") return full(`event ${opts.event} requires the full suite`);
  if (actual.entries.some(({ status }) => !/^[AM]$/.test(status)))
    return full("renamed, deleted or unsupported diff status");
  if (!changed.length) return full("empty diff cannot justify an empty test run");
  if (
    changed.some(
      (path) => nonImported.test(path) || !knownSource.test(path) || !sourceFile.test(path),
    )
  ) {
    return full("changed non-imported input, configuration, generated client or unsupported path");
  }

  let ts;
  try {
    ts = require("typescript");
  } catch {
    return full("existing TypeScript compiler API is unavailable");
  }
  const tracked = new Set(git(opts.root, ["ls-files", "-z"]).split("\0").filter(Boolean));
  if ([...tracked].some((path) => !excluded.test(path) && runnerConfig.test(path))) {
    return full(
      "test-runner configuration can introduce implicit dependencies outside the import graph",
    );
  }
  for (const path of tracked) {
    if (excluded.test(path) || !/(?:^|\/)package\.json$/.test(path)) continue;
    try {
      const pkg = JSON.parse(readFileSync(resolve(opts.root, path), "utf8"));
      if (pkg.scripts?.test || pkg.jest || pkg.ava)
        return full("package test commands and runner inputs are not modeled");
    } catch {
      return full(`cannot inspect package test inputs: ${path}`);
    }
  }
  if (
    [...tracked].some(
      (path) => sourceFile.test(path) && !excluded.test(path) && implicitSetup.test(path),
    )
  ) {
    return full("implicit setup, teardown or polyfill inputs require the full suite");
  }
  const tests = [...tracked].filter((path) => testFile.test(path) && !excluded.test(path)).sort();
  const graph = new Map();
  const configs = new Map();
  let unsafe;
  const localPath = (path) => relative(opts.root, path).split(sep).join("/");

  function compilerOptions(path) {
    const config = ts.findConfigFile(dirname(path), ts.sys.fileExists);
    const inside =
      config &&
      !relative(opts.root, config).startsWith(`..${sep}`) &&
      !isAbsolute(relative(opts.root, config));
    const key = inside ? config : "default";
    if (!configs.has(key)) {
      let parsed = { options: {} };
      if (inside) {
        const read = ts.readConfigFile(config, ts.sys.readFile);
        if (read.error) throw new Error(`unreadable tsconfig: ${localPath(config)}`);
        parsed = ts.parseJsonConfigFileContent(read.config, ts.sys, dirname(config));
        if (parsed.errors.some((error) => error.code !== 18003))
          throw new Error(`unsupported tsconfig: ${localPath(config)}`);
      }
      configs.set(key, {
        module: ts.ModuleKind.ESNext,
        moduleResolution: ts.ModuleResolutionKind.Bundler,
        ...parsed.options,
        allowJs: true,
        noEmit: true,
      });
    }
    return configs.get(key);
  }

  function visit(path) {
    if (graph.has(path)) return;
    const edges = new Set();
    graph.set(path, edges);
    const absolute = resolve(opts.root, path);
    const ast = ts.createSourceFile(
      path,
      readFileSync(absolute, "utf8"),
      ts.ScriptTarget.Latest,
      true,
    );
    if (ast.parseDiagnostics.length) throw new Error(`cannot parse ${path}`);
    const imports = [];
    function inspect(node) {
      if ((ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) && node.moduleSpecifier)
        imports.push(node.moduleSpecifier);
      if (ts.isImportEqualsDeclaration(node) && ts.isExternalModuleReference(node.moduleReference))
        imports.push(node.moduleReference.expression);
      if (ts.isImportTypeNode(node) && ts.isLiteralTypeNode(node.argument))
        imports.push(node.argument.literal);
      if (ts.isCallExpression(node)) {
        if (node.expression.kind === ts.SyntaxKind.ImportKeyword)
          unsafe = `dynamic import in ${path}`;
        if (ts.isIdentifier(node.expression) && node.expression.text === "require")
          imports.push(node.arguments[0]);
        if (
          ts.isPropertyAccessExpression(node.expression) &&
          node.expression.name.text === "require"
        )
          unsafe = `indirect require in ${path}`;
        if (node.expression.getText(ast) === "import.meta.glob") unsafe = `glob inputs in ${path}`;
      }
      if (ts.isNewExpression(node) && node.expression.getText(ast) === "URL")
        unsafe = `non-imported URL input in ${path}`;
      ts.forEachChild(node, inspect);
    }
    inspect(ast);
    for (const node of imports) {
      if (!node || !ts.isStringLiteralLike(node)) {
        unsafe = `nonliteral dependency in ${path}`;
        continue;
      }
      const name = node.text;
      const builtin = name.replace(/^node:/, "");
      if (nonImportModules.has(builtin)) {
        unsafe = `non-imported runtime inputs via ${name} in ${path}`;
        continue;
      }
      if (builtins.has(builtin)) continue;
      const found = ts.resolveModuleName(
        name,
        absolute,
        compilerOptions(absolute),
        ts.sys,
      ).resolvedModule;
      if (!found) {
        unsafe = `unresolved import ${name} in ${path}`;
        continue;
      }
      const dependency = localPath(found.resolvedFileName);
      if (dependency.split("/").includes("node_modules")) continue;
      if (!tracked.has(dependency) || !sourceFile.test(dependency) || excluded.test(dependency)) {
        unsafe = `unsupported dependency ${dependency} in ${path}`;
        continue;
      }
      edges.add(dependency);
      visit(dependency);
    }
  }

  try {
    for (const path of tests) visit(path);
  } catch (error) {
    return full(error.message);
  }
  if (unsafe) return full(unsafe);
  const changedSet = new Set(changed);
  function reaches(path, seen = new Set()) {
    if (changedSet.has(path)) return true;
    if (seen.has(path)) return false;
    seen.add(path);
    return [...(graph.get(path) ?? [])].some((dependency) => reaches(dependency, seen));
  }
  const selected = tests.filter((path) => reaches(path));
  if (!selected.length) return full("no reachable tests; refusing a zero-test selection");
  return {
    ...result,
    mode: "selected",
    tests: selected,
    reason: "tracked test import graph reaches actual changed sources",
  };
}

try {
  process.stdout.write(`${JSON.stringify(select(options(process.argv.slice(2))))}\n`);
} catch (error) {
  process.stderr.write(`ci-select-tests: ${error.message}\n`);
  process.exitCode = 2;
}
