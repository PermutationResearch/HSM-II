// Run the catalog checks in a disposable copy. Never install test data into
// the operator's agent roots or use it to refresh the expected proof.
import { createHash } from "node:crypto";
import {
  appendFileSync,
  cpSync,
  existsSync,
  lstatSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

const root = mkdtempSync(join(tmpdir(), "catalog-proof-"));
const catalog = resolve(process.argv[2] ?? ".ci/catalog");
const json = (path) => JSON.parse(readFileSync(path, "utf8"));

for (const path of [
  "skills",
  ".agents/skills",
  ".claude/skills",
  "scripts/check-skill-catalog.mjs",
]) {
  cpSync(path, join(root, path), { recursive: true, verbatimSymlinks: true });
}

// Reproduce the v1 lock's locale-sorted path + file bytes digest.
const lock = json("skills-lock.json");
if (lock.version !== 1) throw Error("Unsupported skills lock");
for (const [name, entry] of Object.entries(lock.skills)) {
  if (entry.source !== "mattpocock/skills") continue;
  const pkg = join(catalog, dirname(entry.skillPath));
  const dest = join(root, ".agents/skills", name);
  const digest = createHash("sha256");
  for (const file of readdirSync(pkg, { recursive: true }).sort((a, b) => a.localeCompare(b))) {
    const path = join(pkg, file);
    const info = lstatSync(path);
    if (info.isDirectory()) continue;
    if (!info.isFile()) throw Error("Unexpected link in dependency: " + name);
    digest.update(file).update(readFileSync(path));
  }
  if (digest.digest("hex") !== entry.computedHash) throw Error("Catalog digest mismatch: " + name);
  if (!existsSync(dest)) cpSync(pkg, dest, { recursive: true });
}

if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, "root=" + root + "\n");
console.log(root);
