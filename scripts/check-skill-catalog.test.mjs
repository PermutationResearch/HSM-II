import assert from "node:assert/strict";
import { mkdtempSync, rmSync, mkdirSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { auditSkillCatalog } from "./check-skill-catalog.mjs";

function fixtureRoot() {
  return mkdtempSync(join(tmpdir(), "hsm-skill-catalog-"));
}

function writeSkill(root, slug, name, body) {
  const directory = join(root, slug);
  mkdirSync(directory, { recursive: true });
  writeFileSync(
    join(directory, "SKILL.md"),
    `---\nname: ${name}\ndescription: ${name} fixture\n---\n${body}\n`,
  );
}

test("first root is canonical when duplicate skills are byte-identical", async () => {
  const root = fixtureRoot();
  try {
    writeSkill(join(root, "canonical"), "focus", "focus", "same body");
    writeSkill(join(root, "mirror"), "focus", "focus", "same body");
    const report = await auditSkillCatalog(["canonical", "mirror"], root);
    assert.equal(report.duplicate_runtime_slugs.length, 0);
    assert.equal(report.duplicate_declared_names.length, 0);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("divergent duplicate runtime slugs identify the first root as canonical", async () => {
  const root = fixtureRoot();
  try {
    writeSkill(join(root, "canonical"), "focus", "focus", "canonical body");
    writeSkill(join(root, "mirror"), "focus", "focus", "stale body");
    const report = await auditSkillCatalog(["canonical", "mirror"], root);
    assert.equal(report.duplicate_runtime_slugs.length, 1);
    assert.equal(report.duplicate_runtime_slugs[0].identity, "focus");
    assert.equal(report.duplicate_runtime_slugs[0].canonical.path, "canonical/focus/SKILL.md");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("divergent declared names are rejected even when their runtime slugs differ", async () => {
  const root = fixtureRoot();
  try {
    writeSkill(join(root, "canonical"), "focus-a", "focus", "canonical body");
    writeSkill(join(root, "mirror"), "focus-b", "focus", "different body");
    const report = await auditSkillCatalog(["canonical", "mirror"], root);
    assert.equal(report.duplicate_runtime_slugs.length, 0);
    assert.equal(report.duplicate_declared_names.length, 1);
    assert.equal(report.duplicate_declared_names[0].identity, "focus");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("directory symlinks are scanned once, like the runtime catalog", async () => {
  const root = fixtureRoot();
  try {
    writeSkill(join(root, "canonical"), "focus", "focus", "same body");
    symlinkSync(join(root, "canonical", "focus"), join(root, "mirror"), "dir");
    const report = await auditSkillCatalog(["canonical", "."], root);
    assert.equal(report.discovered, 2);
    assert.equal(report.duplicate_runtime_slugs.length, 0);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a broken link is an error unless skills-lock.json lists the skill", async () => {
  const root = fixtureRoot();
  try {
    writeSkill(join(root, "skills"), "focus", "focus", "body");
    symlinkSync("../gone/locked", join(root, "skills", "locked"));
    symlinkSync("../gone/stray", join(root, "skills", "stray"));
    writeFileSync(join(root, "skills-lock.json"), JSON.stringify({ skills: { locked: {} } }));
    const report = await auditSkillCatalog(["skills"], root);
    assert.equal(report.discovered, 1, "intact skills are still found");
    assert.deepEqual(
      report.not_installed.map((link) => link.path),
      ["skills/locked"],
    );
    assert.deepEqual(
      report.broken_links.map((link) => link.path),
      ["skills/stray"],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
