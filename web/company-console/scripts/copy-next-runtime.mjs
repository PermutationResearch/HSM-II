import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";

// Next's route tracing can exclude runtime files when node_modules resolves
// outside the app through a symlink. Ship its runtime package as a complete
// package so bare next/* imports never fall back to a build-machine install.
export function copyNextRuntime(appRoot, standaloneRoot) {
  const require = createRequire(path.join(appRoot, "package.json"));
  const source = fs.realpathSync(path.dirname(require.resolve("next/package.json")));
  const destination = path.join(standaloneRoot, "node_modules", "next");
  fs.rmSync(destination, { recursive: true, force: true });
  fs.mkdirSync(path.dirname(destination), { recursive: true });
  fs.cpSync(source, destination, { recursive: true, dereference: true });
  copyNextRuntimeDependencies(appRoot, standaloneRoot);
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
export function copyNextRuntimeDependencies(appRoot, standaloneRoot) {
  const require = createRequire(path.join(appRoot, "package.json"));
  const source = installedPackage(require, "next");
  const destination = path.join(standaloneRoot, "node_modules", "next");
  copyDependencies(source, destination, new Map([[source, destination]]));
}

function copyDependencies(source, destination, ancestors) {
  const manifest = JSON.parse(fs.readFileSync(path.join(source, "package.json"), "utf8"));
  const require = createRequire(path.join(source, "package.json"));
  const optional = manifest.optionalDependencies ?? {};
  const dependencies = { ...manifest.dependencies, ...optional };
  for (const name of Object.keys(dependencies)) {
    let installed;
    try {
      installed = installedPackage(require, name);
    } catch (error) {
      if (Object.hasOwn(optional, name) && error.code === "MODULE_NOT_FOUND") continue;
      throw error;
    }
    const target = path.join(destination, "node_modules", name);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.rmSync(target, { recursive: true, force: true });
    const ancestor = ancestors.get(installed);
    if (ancestor) {
      fs.symlinkSync(path.relative(path.dirname(target), ancestor), target);
      continue;
    }
    fs.cpSync(installed, target, { recursive: true, dereference: true });
    copyDependencies(installed, target, new Map([...ancestors, [installed, target]]));
  }
}
