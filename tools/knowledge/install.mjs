// Standalone install. No dependency downloads or modifications to shell startup files.
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { isAbsolute, join } from "node:path";
import { fileURLToPath } from "node:url";

const target = process.argv[2];
if (!target || !isAbsolute(target) || process.argv.length !== 3) {
  throw new Error("Usage: node tools/knowledge/install.mjs /absolute/bin");
}
const dir = join(target, ".blood-knowledge");
mkdirSync(dir, { recursive: true });
const stage = mkdtempSync(join(target, ".knowledge-install-"));
try {
  for (const name of [
    "cache",
    "cli",
    "feedback",
    "hsm",
    "project",
    "server",
    "skills",
    "snapshot",
  ]) {
    const file = name + ".mjs";
    const source = fileURLToPath(new URL(file, import.meta.url));
    copyFileSync(source, join(stage, file));
    renameSync(join(stage, file), join(dir, file));
  }
  for (const file of [
    "experience.py",
    "experience_bench.py",
    "experience_model.swift",
    "blood-experience",
  ]) {
    copyFileSync(new URL(file, import.meta.url), join(stage, file));
    const command = file === "blood-experience";
    chmodSync(join(stage, file), command ? 0o755 : 0o644);
    renameSync(join(stage, file), join(command ? target : dir, file));
  }
  // Ship opt-in hooks privately, without registering global OMP extensions.
  const omp = join(dir, "omp");
  mkdirSync(omp, { recursive: true });
  for (const file of [
    "tool-policy.js",
    "compact.js",
    "project-prefix.js",
    "composer.js",
    "blood-key.js",
    "blood-omp.mjs",
  ]) {
    copyFileSync(new URL("./omp/" + file, import.meta.url), join(stage, file));
    renameSync(join(stage, file), join(omp, file));
  }
  // The Agent helper receives a deliberately minimal PATH. Pin this Node executable.
  const quote = (s) => "'" + s.replaceAll("'", "'\\''") + "'";
  for (const [name, destination, module] of [
    ["blood-knowledge", target, join(dir, "cli.mjs")],
    ["blood-omp", omp, join(omp, "blood-omp.mjs")],
  ]) {
    const wrapper = join(stage, name);
    writeFileSync(
      wrapper,
      "#!/bin/sh\nexec " + quote(process.execPath) + " " + quote(module) + ' "$@"\n',
    );
    chmodSync(wrapper, 0o755);
    renameSync(wrapper, join(destination, name));
  }
} finally {
  rmSync(stage, { recursive: true, force: true });
}
