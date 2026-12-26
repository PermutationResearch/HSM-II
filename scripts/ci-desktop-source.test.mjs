import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync, unlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const path =
  process.env.HSM_DESKTOP_SOURCE_ACTION ??
  fileURLToPath(new URL("../.github/actions/desktop-source/action.yml", import.meta.url));
const action = JSON.parse(
  execFileSync(
    process.env.HSM_CI_BUN ?? "bun",
    ["-e", "process.stdout.write(JSON.stringify(Bun.YAML.parse(await Bun.stdin.text())))"],
    { input: readFileSync(path, "utf8"), encoding: "utf8" },
  ),
);
const required = [
  "crates/engine/src/company_surfaces.rs",
  "crates/company-os-viewport/src/workflow_story.rs",
  "crates/engine/src/company_workflow_story.rs",
  "crates/ui/src/workflow_story.rs",
  "crates/ui/src/openui_visualization.rs",
  "crates/ui/assets/openui/renderer.js",
  "scripts/verify-openui-document.sh",
  "apps/zeron/src/main.rs",
  "scripts/fetch-rtk.sh",
  "scripts/package-linux.sh",
  "scripts/package-macos.sh",
  "apps/zeron/src/company_os_supervisor.rs",
  "apps/zeron/src/daemon.rs",
  "apps/zeron/src/update_cli.rs",
  "crates/company-os-viewport/src/lib.rs",
  "crates/rpc/Cargo.toml",
  "crates/ui/src/company.rs",
  "crates/ui/src/company/first_run.rs",
  "crates/update/src/lib.rs",
  "edge/src/update-log.test.ts",
  "scripts/e2e-smoke-contract.test.sh",
  // The release manifest digests the desktop lockfile.
  "Cargo.lock",
];
const cleanEnv = Object.fromEntries(
  Object.entries(process.env).filter(
    ([key]) =>
      !key.startsWith("GIT_") && key !== "NODE_TEST_CONTEXT" && key !== "DESKTOP_READ_TOKEN",
  ),
);
const step = (id) => action.runs.steps.find((candidate) => candidate.id === id);

function shell(id, cwd, env = {}) {
  const child = spawnSync("bash", ["-c", step(id).run], {
    cwd,
    env: { ...cleanEnv, ...env },
    encoding: "utf8",
  });
  assert.ifError(child.error);
  return child;
}

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "desktop-source-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const directory = join(root, "external/company-os-desktop");
  mkdirSync(directory, { recursive: true });
  for (const file of required) {
    const target = join(directory, file);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, "// fixture source\n");
  }
  const git = (...args) =>
    execFileSync("git", args, { cwd: directory, env: cleanEnv, encoding: "utf8" }).trim();
  git("init", "-q");
  git("add", "--", ...required);
  git(
    "-c",
    "user.name=Fixture",
    "-c",
    "user.email=fixture@example.test",
    "commit",
    "-qm",
    "source fixture",
  );
  return { root, directory, git, sha: git("rev-parse", "HEAD") };
}

test("the action pins desktop source and rejects missing authentication before checkout", () => {
  assert.equal(action.inputs.token.required, true);
  assert.equal(action.inputs.token.default, undefined);
  assert.deepEqual(
    action.runs.steps.map(({ id }) => id),
    ["require-token", "checkout", "verify"],
  );
  assert.equal(step("require-token").env.DESKTOP_READ_TOKEN, "${{ inputs.token }}");
  assert.equal(step("require-token")["continue-on-error"], undefined);
  for (const entry of action.runs.steps) {
    assert.equal(
      entry.if,
      undefined,
      "required source preparation must not be conditionally skipped",
    );
    assert.equal(entry["continue-on-error"], undefined, "dependency failures must remain failures");
  }
  assert.equal(step("checkout").uses, "actions/checkout@11d5960a326750d5838078e36cf38b85af677262");
  assert.equal(step("checkout").with.repository, "PermutationResearch/company-os-desktop");
  assert.equal(step("checkout").with.ref, "f1ce5fb10ad6f31865729c6cbadfd51b3e66cef9");
  assert.equal(step("checkout").with.path, "external/company-os-desktop");
  assert.equal(step("checkout").with.token, "${{ inputs.token }}");
  assert.equal(step("checkout").with.filter, "blob:none");
  assert.equal(step("checkout").with["fetch-depth"], 0);
  assert.equal(step("checkout").with["persist-credentials"], false);
  assert.equal(step("checkout").with["sparse-checkout-cone-mode"], false);
  assert.deepEqual(
    step("checkout").with["sparse-checkout"].trim().split("\n"),
    required.map((file) => `/${file}`),
  );
  assert.equal(step("verify").env.EXPECTED_DESKTOP_SHA, step("checkout").with.ref);
  assert.equal(step("verify")["working-directory"], "${{ github.workspace }}");
  assert.doesNotMatch(JSON.stringify(action), /github\.token|secrets\.GITHUB_TOKEN/);
});

test("the real authentication guard fails closed without revealing a provided token", () => {
  for (const token of [undefined, "", " \n\t"]) {
    const env = token === undefined ? {} : { DESKTOP_READ_TOKEN: token };
    const child = shell("require-token", undefined, env);
    assert.equal(child.status, 1, child.stdout + child.stderr);
    assert.match(child.stdout + child.stderr, /Desktop checkout token is required/);
  }
  const token = "read-only-token-fixture";
  const child = shell("require-token", undefined, { DESKTOP_READ_TOKEN: token });
  assert.equal(child.status, 0, child.stdout + child.stderr);
  assert.ok(!(child.stdout + child.stderr).includes(token));
});

test("verification accepts real matching Git HEAD and rejects a different commit", (t) => {
  const { root, directory, git, sha } = fixture(t);
  const accepted = shell("verify", root, { EXPECTED_DESKTOP_SHA: sha });
  assert.equal(accepted.status, 0, accepted.stdout + accepted.stderr);
  writeFileSync(join(directory, "new-revision"), "different commit\n");
  git("add", "--", "new-revision");
  git(
    "-c",
    "user.name=Fixture",
    "-c",
    "user.email=fixture@example.test",
    "commit",
    "-qm",
    "new revision",
  );
  const rejected = shell("verify", root, { EXPECTED_DESKTOP_SHA: sha });
  assert.equal(rejected.status, 1, rejected.stdout + rejected.stderr);
  assert.match(rejected.stdout + rejected.stderr, /Desktop source HEAD/);
});

test("every required source file is mandatory even at the correct Git HEAD", (t) => {
  const { root, directory, sha } = fixture(t);
  for (const file of required) {
    unlinkSync(join(directory, file));
    const child = shell("verify", root, { EXPECTED_DESKTOP_SHA: sha });
    assert.equal(child.status, 1, `${file}: ${child.stdout}${child.stderr}`);
    assert.ok((child.stdout + child.stderr).includes(file));
    writeFileSync(join(directory, file), "// fixture source\n");
  }
});
