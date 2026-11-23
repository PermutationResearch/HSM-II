import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const cli =
  process.env.HSM_CI_COGNITIVE_ARTIFACT ??
  fileURLToPath(new URL("./ci-cognitive-artifact.mjs", import.meta.url));
const env = Object.fromEntries(
  Object.entries(process.env).filter(
    ([key]) => !key.startsWith("GIT_") && key !== "NODE_TEST_CONTEXT" && key !== "NODE_OPTIONS",
  ),
);

function fixture(t, variant = "default") {
  const directory = mkdtempSync(join(tmpdir(), "ci-cognitive-artifact-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const root = join(directory, "source");
  const payload = join(directory, "payload");
  mkdirSync(root);
  mkdirSync(payload);
  const git = (...args) => execFileSync("git", args, { cwd: root, env, encoding: "utf8" });
  git("init", "-q");
  writeFileSync(join(root, "source.rs"), "committed source\n");
  git("add", ".");
  git(
    "-c",
    "user.name=Fixture",
    "-c",
    "user.email=fixture@example.invalid",
    "commit",
    "-qm",
    "source",
  );
  const revision = git("rev-parse", "HEAD").trim();
  for (const name of ["hsm-eval", "hsm_trace2skill"]) {
    writeFileSync(join(payload, name), "#!/bin/sh\nexit 0\n");
    chmodSync(join(payload, name), 0o755);
  }
  // Hash handoff tests use opaque bytes; only the Rust integration test can
  // establish that a real synthetic World snapshot round-trips successfully.
  if (variant === "default")
    writeFileSync(join(payload, "world.bincode"), "opaque synthetic placeholder");
  const identity = {
    root,
    directory: payload,
    revision,
    variant,
    toolchain: "rustc fixture",
    target: "x86_64-unknown-linux-gnu",
    platform: "Linux/X64",
    "run-id": "42",
    attempt: "1",
  };
  const invoke = (command, overrides = {}) => {
    const args = Object.entries({ ...identity, ...overrides }).flatMap(([key, value]) => [
      `--${key}`,
      value,
    ]);
    const child = spawnSync(process.execPath, [cli, command, ...args], { env, encoding: "utf8" });
    assert.ifError(child.error);
    return child;
  };
  const create = invoke("create");
  assert.equal(create.status, 0, create.stderr);
  return { root, payload, invoke, manifest: join(payload, "manifest.json") };
}

test("a current-run manifest verifies exactly named executable binaries and the synthetic fixture", (t) => {
  const repo = fixture(t);
  const result = repo.invoke("verify");
  assert.equal(result.status, 0, result.stderr);
  const verified = JSON.parse(result.stdout);
  assert.equal(verified.verified, true);
  assert.deepEqual(verified.features, ["default"]);
  const manifest = JSON.parse(readFileSync(repo.manifest, "utf8"));
  assert.deepEqual(Object.keys(manifest.files), ["hsm-eval", "hsm_trace2skill", "world.bincode"]);
  assert.ok(
    Object.values(manifest.files).every(
      ({ bytes, sha256 }) => bytes > 0 && /^[a-f0-9]{64}$/.test(sha256),
    ),
  );
});

test("foreign revision, toolchain, target, architecture, run and attempt are refused", (t) => {
  const repo = fixture(t);
  for (const mismatch of [
    { revision: "f".repeat(40) },
    { toolchain: "rustc other" },
    { target: "aarch64-unknown-linux-gnu" },
    { platform: "Linux/ARM64" },
    { "run-id": "43" },
    { attempt: "2" },
  ]) {
    const result = repo.invoke("verify", mismatch);
    assert.equal(result.status, 2, JSON.stringify(mismatch));
    assert.match(result.stderr, /mismatch|differs from checked-out source/);
  }
});

test("feature-expanded and default artifacts cannot be interchanged or relabeled as another profile", (t) => {
  const repo = fixture(t, "ollama-tui");
  assert.equal(repo.invoke("verify").status, 0);
  assert.equal(repo.invoke("verify", { variant: "default" }).status, 2);
  const manifest = JSON.parse(readFileSync(repo.manifest, "utf8"));
  for (const [key, value] of [
    ["profile", "release"],
    ["features", ["default"]],
  ]) {
    writeFileSync(repo.manifest, JSON.stringify({ ...manifest, [key]: value }));
    const result = repo.invoke("verify");
    assert.equal(result.status, 2);
    assert.match(result.stderr, /profile mismatch|features mismatch/);
  }
});

test("changed bytes, missing payloads and lost executable permission cannot fall back to a build", (t) => {
  for (const change of [
    (repo) => writeFileSync(join(repo.payload, "hsm-eval"), "#!/bin/sh\nexit 1\n"),
    (repo) => unlinkSync(join(repo.payload, "world.bincode")),
    (repo) => chmodSync(join(repo.payload, "hsm_trace2skill"), 0o644),
  ]) {
    const repo = fixture(t);
    change(repo);
    const result = repo.invoke("verify");
    assert.equal(result.status, 2);
    assert.match(result.stderr, /hash\/size mismatch|ENOENT|not executable/);
  }
});

test("tracked edits and untracked source changes refuse stale prebuilt substitution", (t) => {
  for (const path of ["source.rs", "new-source.rs"]) {
    const repo = fixture(t);
    writeFileSync(join(repo.root, path), "changed source\n");
    const result = repo.invoke("verify");
    assert.equal(result.status, 2);
    assert.match(result.stderr, /source tree is dirty/);
  }
});
