import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";

const directory =
  process.env.HSM_CI_WORKFLOW_DIRECTORY ??
  new URL("../.github/workflows/", import.meta.url).pathname;
const files = readdirSync(directory)
  .filter((name) => /\.ya?ml$/.test(name))
  .sort();

// Actions consume these public step inputs as strings. The repository uses
// block mappings; reject unsupported mappings instead of silently defaulting.
function actionInputs(source, action) {
  const starts = [...source.matchAll(/^      - /gm)];
  return starts.flatMap((start, index) => {
    const step = source.slice(start.index, starts[index + 1]?.index ?? source.length);
    const uses = step.match(/^\s*(?:- )?uses: ([^\s#]+)/m)?.[1];
    if (!uses?.startsWith(`${action}@`)) return [];
    const inputs = {};
    const withLine = step.match(/^        with:(.*)$/m);
    if (withLine) {
      assert.equal(withLine[1].trim(), "", `${action}: use a supported block input mapping`);
      const block = step.slice(withLine.index + withLine[0].length).split("\n");
      for (const line of block) {
        if (!line.trim() || line.trimStart().startsWith("#")) continue;
        if (line.search(/\S/) < 10) break;
        const entry = line.match(/^          ([\w-]+):\s*(.*?)\s*$/);
        assert.ok(entry, `${action}: unsupported input line ${line}`);
        assert.ok(!(entry[1] in inputs), `${action}: duplicate input ${entry[1]}`);
        inputs[entry[1]] = entry[2].replace(/\s+#.*$/, "").replace(/^(["'])(.*)\1$/, "$2");
      }
    }
    const id = step.match(/^        id: ([\w-]+)$/m)?.[1];
    return [{ id, inputs, condition: step.match(/^(?:        |      - )if:\s*(.+)$/m)?.[1] }];
  });
}

function resolve(value, github) {
  if (value === undefined) return undefined;
  const expression = value.match(/^\$\{\{\s*(.*?)\s*\}\}$/)?.[1];
  const matrix = { suite: { kind: "rust", id: "rust:workspace" } };
  return expression === undefined
    ? value
    : Function("github", "matrix", `return (${expression});`)(github, matrix);
}

for (const file of files) {
  const source = readFileSync(join(directory, file), "utf8");
  const checkouts = actionInputs(source, "actions/checkout");
  test(`${file}: checkouts fetch complete commit history without historical blobs`, () => {
    assert.ok(checkouts.length, "workflow must check out its source");
    for (const { inputs } of checkouts) {
      assert.equal(
        Number(inputs["fetch-depth"] ?? 1),
        0,
        "changed-input and baseline checks need full history",
      );
      assert.equal(
        inputs.filter,
        "blob:none",
        "full history must omit unrequested historical blobs",
      );
    }
  });

  const caches = actionInputs(source, "Swatinem/rust-cache");
  if (caches.length) {
    test(`${file}: Rust cache restores on PRs and only main can save, including after failure`, () => {
      if (file === "full-suite.yml") {
        assert.deepEqual(
          caches.map(({ id }) => id),
          ["workspace_probe", "rust_cache", "workspace_seed"],
        );
      }
      for (const { id, inputs, condition } of caches) {
        // The original restore must still save on main even after failure.
        // The additional lookup never saves, and the dedicated producer must
        // never persist a partially compiled dependency graph.
        const probe = file === "full-suite.yml" && id === "workspace_probe";
        const seed = file === "full-suite.yml" && id === "workspace_seed";
        assert.equal(inputs["lookup-only"] ?? "false", String(probe));
        // Pinned rust-cache defaults: save-if=true, cache-on-failure=false.
        // Its post step runs on success OR cache-on-failure, then gates saving
        // on save-if. Evaluate both gates for actual event/ref combinations.
        for (const [event_name, ref, save] of [
          ["push", "refs/heads/main", true],
          ["schedule", "refs/heads/main", true],
          ["workflow_dispatch", "refs/heads/main", true],
          ["pull_request", "refs/pull/12/merge", false],
          ["push", "refs/heads/feature", false],
          ["merge_group", "refs/heads/gh-readonly-queue/main/pr-12", false],
          ["push", "refs/tags/v1.0.0", false],
        ]) {
          const github = { event_name, ref };
          const enabled =
            condition === undefined
              ? "true"
              : resolve(condition.startsWith("${{") ? condition : `\${{ ${condition} }}`, github);
          assert.equal(
            String(enabled),
            "true",
            "Rust cache restore must remain available in Rust lanes",
          );
          for (const success of [true, false]) {
            const postRuns =
              success || String(resolve(inputs["cache-on-failure"] ?? "false", github)) === "true";
            const saved =
              postRuns && String(resolve(inputs["save-if"] ?? "true", github)) === "true";
            assert.equal(
              saved,
              save && !probe && (!seed || success),
              `${event_name} ${ref} success=${success}: wrong cache save behavior`,
            );
          }
        }
      }
    });
  }
}

test("paired benchmarks restore on every ref and save only a missing main cache", () => {
  const source = readFileSync(join(directory, "benchmark.yml"), "utf8");
  assert.equal(actionInputs(source, "actions/cache").length, 0, "implicit cache writes on PRs");
  const restores = actionInputs(source, "actions/cache/restore");
  const saves = actionInputs(source, "actions/cache/save");
  assert.equal(restores.length, 1);
  assert.equal(saves.length, 1);
  assert.equal(restores[0].condition, undefined);
  assert.equal(saves[0].inputs.path, restores[0].inputs.path);
  assert.match(source, /^        id: benchmark_cache$/m);
  assert.equal(saves[0].inputs.key, "${{ steps.benchmark_cache.outputs.cache-primary-key }}");
  const save = Function(
    "github",
    "steps",
    "return (" + saves[0].condition.replaceAll(".cache-hit", '["cache-hit"]') + ")",
  );
  for (const [event_name, ref, hit, expected] of [
    ["pull_request", "refs/pull/42/merge", "", false],
    ["merge_group", "refs/heads/main", "", false],
    ["push", "refs/heads/other", "", false],
    ["push", "refs/heads/main", "true", false],
    ["push", "refs/heads/main", "false", true],
    ["push", "refs/heads/main", "", true],
  ])
    assert.equal(
      save({ event_name, ref }, { benchmark_cache: { outputs: { "cache-hit": hit } } }),
      expected,
    );
});
