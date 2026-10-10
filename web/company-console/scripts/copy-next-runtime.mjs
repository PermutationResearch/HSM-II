import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";

// Next's route tracing can exclude runtime files when node_modules resolves
// outside the app through a symlink. Ship its runtime package as a complete
// package so bare next/* imports never fall back to a build-machine install.
export function copyNextRuntime(appRoot, standaloneRoot) {
  const require = createRequire(path.join(appRoot, "package.json"));
  const source = fs.realpathSync(path.dirname(require.resolve("next/package.json")));
  const deployment = canonicalDestination(standaloneRoot);
  const packages = appPackages(appRoot, standaloneRoot);
  for (const installed of packages.keys()) assertDisjoint(installed, deployment);
  prepareRuntimeDirectory(standaloneRoot);
  const destination = path.join(standaloneRoot, "node_modules", "next");
  fs.rmSync(destination, { recursive: true, force: true });
  fs.mkdirSync(path.dirname(destination), { recursive: true });
  fs.cpSync(source, destination, { recursive: true, dereference: true, mode: fs.constants.COPYFILE_FICLONE });
  copyNextRuntimeDependencies(appRoot, standaloneRoot, packages);
  copyAppRuntimeDependencies(appRoot, standaloneRoot, packages);
}

function installedPackage(require, name) {
  try {
    return fs.realpathSync(path.dirname(require.resolve(`${name}/package.json`)));
  } catch (manifestError) {
    // Export maps can hide package.json and expose only an import entry.
    // Search Node's package lookup roots without requiring an entry point.
    for (const root of require.resolve.paths(name) ?? []) {
      const directory = path.join(root, name);
      const manifest = path.join(directory, "package.json");
      if (fs.existsSync(manifest) && JSON.parse(fs.readFileSync(manifest, "utf8")).name === name) {
        return fs.realpathSync(directory);
      }
    }
    throw manifestError;
  }
}

// Keep dependencies nested under their owner: flattening can replace another
// traced package's dependency with a different locked version.
function copyNextRuntimeDependencies(appRoot, standaloneRoot, packages) {
  const require = createRequire(path.join(appRoot, "package.json"));
  const source = installedPackage(require, "next");
  const destination = path.join(standaloneRoot, "node_modules", "next");
  prepareRuntimeDirectory(standaloneRoot);
  copyDependencies(source, destination, packages, new Set(), standaloneRoot);
}

function copyAppRuntimeDependencies(appRoot, standaloneRoot, packages) {
  // Next tracing can omit all dependencies when the entire node_modules tree
  // lives outside the app. Retain the installed production dependency graph.
  prepareRuntimeDirectory(standaloneRoot);
  copyDependencies(appRoot, standaloneRoot, packages, new Set(["next"]));
}

function appPackages(appRoot, standaloneRoot) {
  const manifest = JSON.parse(fs.readFileSync(path.join(appRoot, "package.json"), "utf8"));
  const require = createRequire(path.join(appRoot, "package.json"));
  const packages = new Map();
  for (const name of Object.keys({ ...manifest.dependencies, ...manifest.optionalDependencies })) {
    try {
      packages.set(installedPackage(require, name), path.join(standaloneRoot, "node_modules", name));
    } catch (error) {
      if (!Object.hasOwn(manifest.optionalDependencies ?? {}, name) || error.code !== "MODULE_NOT_FOUND") throw error;
    }
  }
  packages.set(installedPackage(require, "next"), path.join(standaloneRoot, "node_modules", "next"));
  return packages;
}

function copyDependencies(source, destination, ancestors, omitted = new Set(), deploymentRoot = destination) {
  const manifest = JSON.parse(fs.readFileSync(path.join(source, "package.json"), "utf8"));
  const require = createRequire(path.join(source, "package.json"));
  const optional = manifest.optionalDependencies ?? {};
  const peers = Object.fromEntries(Object.entries(manifest.peerDependencies ?? {})
    .filter(([name]) => !manifest.peerDependenciesMeta?.[name]?.optional));
  const dependencies = { ...peers, ...manifest.dependencies, ...optional };
  for (const name of Object.keys(dependencies)) {
    if (omitted.has(name)) continue;
    let installed;
    try {
      installed = installedPackage(require, name);
    } catch (error) {
      if (Object.hasOwn(optional, name) && error.code === "MODULE_NOT_FOUND") continue;
      throw error;
    }
    assertDisjoint(installed, canonicalDestination(deploymentRoot));
    const target = path.join(destination, "node_modules", name);
    assertLocalParents(deploymentRoot, path.dirname(target));
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.rmSync(target, { recursive: true, force: true });
    const ancestor = ancestors.get(installed);
    if (ancestor && ancestor !== target) {
      fs.symlinkSync(path.relative(path.dirname(target), ancestor), target);
      continue;
    }
    fs.cpSync(installed, target, { recursive: true, dereference: true, mode: fs.constants.COPYFILE_FICLONE });
    ancestors.set(installed, target);
    copyDependencies(installed, target, ancestors, new Set(), deploymentRoot);
  }
}

// Tracing may preserve the build machine's entire node_modules symlink. Remove
// only that link; package copying below reconstructs production dependencies.
function prepareRuntimeDirectory(standaloneRoot) {
  fs.mkdirSync(standaloneRoot, { recursive: true });
  assertLocalParents(standaloneRoot, standaloneRoot);
  const modules = path.join(standaloneRoot, "node_modules");
  if (fs.existsSync(modules) && fs.lstatSync(modules).isSymbolicLink()) fs.unlinkSync(modules);
  fs.mkdirSync(modules, { recursive: true });
}

function assertLocalParents(root, directory) {
  const absoluteRoot = path.resolve(root);
  const absoluteDirectory = path.resolve(directory);
  if (absoluteDirectory !== absoluteRoot && !absoluteDirectory.startsWith(`${absoluteRoot}${path.sep}`)) {
    throw new Error("Runtime destination escapes the deployment directory");
  }
  for (let current = absoluteDirectory; ; current = path.dirname(current)) {
    if (fs.existsSync(current) && fs.lstatSync(current).isSymbolicLink()) {
      throw new Error(`Runtime destination has a symlinked parent: ${current}`);
    }
    if (current === absoluteRoot) break;
  }
}

function canonicalDestination(destination) {
  let current = path.resolve(destination);
  const suffix = [];
  while (!fs.existsSync(current)) {
    const parent = path.dirname(current);
    if (parent === current) throw new Error("Runtime destination has no existing ancestor");
    suffix.unshift(path.basename(current));
    current = parent;
  }
  return path.join(fs.realpathSync(current), ...suffix);
}

function assertDisjoint(source, deployment) {
  if (source === deployment || source.startsWith(`${deployment}${path.sep}`) || deployment.startsWith(`${source}${path.sep}`)) {
    throw new Error("Runtime source overlaps the deployment directory");
  }
}
