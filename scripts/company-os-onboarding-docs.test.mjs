import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const quickstart = readFileSync(resolve(root, "docs/QUICKSTART.md"), "utf8");

test("quickstart routes users to the three supported profiles", () => {
  assert.match(quickstart, /^## Default Docker companion$/m);
  assert.match(quickstart, /^## Secured local native workers$/m);
  assert.match(quickstart, /^## Source development$/m);
  assert.doesNotMatch(quickstart, /personal_agent/);
});

test("quickstart documents every public installer option", () => {
  const help = execFileSync("bash", ["install.sh", "--help"], {
    cwd: root,
    encoding: "utf8",
  });
  const flags = [...help.matchAll(/^\s+(--[a-z-]+)/gm)].map((match) => match[1]);

  assert.ok(flags.length > 0, "installer help should expose at least one option");
  for (const flag of flags) {
    assert.ok(quickstart.includes(flag), `quickstart should document ${flag}`);
  }
});

test("agent-assisted install prompt names only real installer options", () => {
  const section = quickstart.match(/^### Agent-assisted installation$([\s\S]*?)^```text$([\s\S]*?)^```$/m);
  assert.ok(section, "quickstart must carry the agent-assisted installation prompt");
  const prompt = section[2];
  const help = execFileSync("bash", ["install.sh", "--help"], { cwd: root, encoding: "utf8" });
  const named = [...prompt.matchAll(/`(--[a-z-]+)/g)].map((match) => match[1]);
  assert.ok(named.length > 0, "the prompt should name the installer options it constrains");
  for (const flag of named) {
    assert.match(help, new RegExp(`^\\s+${flag}\\b`, "m"), `prompt names ${flag}, which install.sh --help does not offer`);
  }
  assert.doesNotMatch(prompt, /\|\s*bash/, "the prompt must not pipe the installer into a shell");
  assert.ok(readme.includes("docs/QUICKSTART.md#agent-assisted-installation"), "README must link the prompt");
});

test("quickstart keeps install, secured execution, and source prerequisites distinct", () => {
  assert.match(quickstart, /Docker is the only prerequisite for this\s+profile/);
  assert.match(quickstart, /--credential-gateway/);
  assert.match(quickstart, /Rust.*Node\.js.*PostgreSQL.*model access/s);
  assert.match(quickstart, /hsm_console/);
});

const readme = readFileSync(resolve(root, "README.md"), "utf8");
const legacyRuntime = readFileSync(resolve(root, "docs/LEGACY_PERSONAL_AGENT_RUNTIME.md"), "utf8");

test("README onboarding keeps one supported install path and defers profiles to the quickstart", () => {
  const foldEnd = readme.indexOf("## YC-Bench");
  assert.ok(foldEnd > 0, "README must still carry the YC-Bench section after onboarding");
  const onboarding = readme.slice(0, foldEnd);
  assert.ok(readme.indexOf("## Install") < readme.indexOf("## Getting Started"), "Install must precede Getting Started");
  assert.doesNotMatch(onboarding, /personal_agent -- /, "legacy personal_agent commands must not appear in onboarding");
  assert.doesNotMatch(onboarding, /cargo run --bin/, "onboarding must not ask users to cargo run a binary");
  assert.doesNotMatch(onboarding, /ANTHROPIC_API_KEY|OPENAI_API_KEY/, "onboarding must not ask for legacy provider keys");
  const installers = onboarding.match(/curl -fsSL https:\/\/raw\.githubusercontent\.com\/HSM-II\/company-os-install\/main\/install\.sh \| bash/g) ?? [];
  assert.equal(installers.length, 1, "exactly one supported install command above the fold");
  for (const anchor of ["default-docker-companion", "secured-local-native-workers", "source-development"]) {
    assert.ok(onboarding.includes(`docs/QUICKSTART.md#${anchor}`), `README must link the ${anchor} profile job`);
    const heading = anchor.split("-").join(" ");
    assert.match(quickstart, new RegExp(`^## ${heading.charAt(0).toUpperCase()}${heading.slice(1)}$`, "mi"), `quickstart anchor ${anchor} must resolve`);
  }
});

test("legacy runtime instructions are quarantined from onboarding but stay findable", () => {
  assert.match(legacyRuntime, /not an\s+onboarding path/i);
  assert.match(legacyRuntime, /personal_agent -- start/);
  assert.ok(readme.includes("docs/LEGACY_PERSONAL_AGENT_RUNTIME.md"), "README must link the legacy page");
  assert.doesNotMatch(legacyRuntime, /install\.sh \| bash/, "the legacy page must not offer the supported installer as its own path");
});
