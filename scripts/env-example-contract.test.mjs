import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";

// .env.example drifted into describing an older world (OPENAI/DATABASE_URL)
// while the live runtime boots from the typed config contract's HSM_* vars and
// the ONE env-file list in config/env-files.txt. This contract pins the
// example file to both sources so it cannot silently rot again: every var the
// Rust config contract reads, and every env file the launchers load, must at
// least be named in .env.example (a commented mention documents it).

const repoRoot = new URL("..", import.meta.url).pathname;

const example = readFileSync(join(repoRoot, ".env.example"), "utf8");
const contract = readFileSync(join(repoRoot, "src/company_os/config_contract.rs"), "utf8");
const envFileList = readFileSync(join(repoRoot, "config/env-files.txt"), "utf8");

test("every config-contract HSM_* var is documented in .env.example", () => {
  const vars = [...new Set(contract.match(/HSM_[A-Z0-9_]+/g) ?? [])].sort();
  assert.ok(vars.length >= 10, `expected the config contract to name HSM_* vars, found ${vars.length}`);
  const missing = vars.filter((name) => !example.includes(name));
  assert.deepEqual(missing, [], `config-contract vars absent from .env.example: ${missing.join(", ")}`);
});

test("every env file the launchers load is named in .env.example", () => {
  const files = envFileList
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith("#"));
  assert.ok(files.length >= 1, "config/env-files.txt listed no env files");
  const missing = files.filter((path) => !example.includes(path));
  assert.deepEqual(missing, [], `env files from config/env-files.txt absent from .env.example: ${missing.join(", ")}`);
});
