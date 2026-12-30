import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const directory =
  process.env.HSM_CI_WORKFLOW_DIRECTORY ??
  fileURLToPath(new URL("../.github/workflows/", import.meta.url));
const routes = {
  "ubuntu-latest": "CI_RUNNER_LINUX",
  "ubuntu-24.04": "CI_RUNNER_LINUX",
  "ubuntu-24.04-arm": "CI_RUNNER_LINUX_ARM64",
  "macos-15-intel": "CI_RUNNER_MACOS_INTEL",
  "macos-15": "CI_RUNNER_MACOS_ARM64",
};
const targetFallbacks = {
  "x86_64-unknown-linux-gnu": "ubuntu-latest",
  "aarch64-unknown-linux-gnu": "ubuntu-24.04-arm",
  "x86_64-apple-darwin": "macos-15-intel",
  "aarch64-apple-darwin": "macos-15",
  "linux/amd64": "ubuntu-latest",
  "linux/arm64": "ubuntu-24.04-arm",
};
// Known compute lanes compile native code, run parallel suites or build images.
// ARM and macOS lanes keep their architecture-specific configuration instead.
const heavy = {
  "benchmark.yml": ["benchmark"],
  "committed-tree-compiles.yml": ["committed-tree-compiles", "committed-tree-starts"],
  "company-os-image.yml": ["build"],
  "company-os-release.yml": ["release-validation"],
  "company-os.yml": [
    "rust-compile-and-routes",
    "console-tests",
    "core-only-composition",
    "postgres-sacred-loops",
    "docker-image",
    "openrouter-smoke",
  ],
  "hsm-agent-release.yml": ["build"],
  "meta-harness.yml": ["smoke-cached", "full-nightly"],
  "full-suite.yml": [
    "suites",
    "rust-workspace",
    "live-console",
    "admission-console",
    "console-renderer",
  ],
  "ci-cognitive-infra.yml": [
    "clippy",
    "workspace-compile",
    "lib-tests",
    "minimal-native-agent",
    "cognitive-build-features",
    "cognitive-build-default",
    "canonical-chat",
    "runtime-baseline",
    "asupersync-candidate",
    "nightly-lbug",
  ],
};
const configured = Object.fromEntries(
  [...Object.values(routes), "CI_RUNNER_LINUX_8_CORE"].map((key) => [key, `configured-${key}`]),
);

function resolve(value, vars, matrix = {}) {
  const expression = value.match(/^\$\{\{\s*(.*?)\s*\}\}$/)?.[1];
  assert.ok(expression, `runner must support repository configuration: ${value}`);
  return Function("vars", "matrix", `return (${expression});`)(vars, matrix);
}

const files = readdirSync(directory)
  .filter((name) => /\.ya?ml$/.test(name))
  .sort();
test("the runner contract inspects a nonempty workflow inventory", () => assert.ok(files.length));
for (const file of files) {
  const source = readFileSync(join(directory, file), "utf8");
  const jobsStart = source.indexOf("\njobs:\n");
  const jobsSource = source.slice(jobsStart + 7);
  const starts = [...jobsSource.matchAll(/^  ([\w-]+):\s*$/gm)];
  test(`${file}: configured runners preserve platforms and compute tiers`, () => {
    assert.ok(jobsStart >= 0 && starts.length, "workflow must declare jobs");
    for (const [index, start] of starts.entries()) {
      const body = jobsSource.slice(start.index, starts[index + 1]?.index ?? jobsSource.length);
      const runner = body.match(/^    runs-on:\s*(.+)$/m)?.[1];
      if (!runner) {
        assert.match(
          body,
          /^    uses: \.\/\.github\/workflows\//m,
          `${start[1]} needs a runner or reusable workflow`,
        );
        continue;
      }
      const entries = [...body.matchAll(/^          - /gm)];
      const matrixEntries = entries.map((entry, index) =>
        Object.fromEntries(
          [
            ...body
              .slice(entry.index, entries[index + 1]?.index ?? body.length)
              .matchAll(/^(?:          - |            )([\w-]+):\s*(.+)$/gm),
          ].map((field) => [field[1], field[2]]),
        ),
      );
      const matrixRunners = [...body.matchAll(/^\s+(?:- )?runner:\s*(.+)$/gm)].map(
        (entry) => entry[1],
      );
      const candidates = runner.includes("matrix.runner") ? matrixRunners : [runner];
      assert.ok(candidates.length, `${start[1]} has no runner matrix values`);
      for (const candidate of candidates) {
        const fallback = resolve(candidate, {});
        assert.ok(routes[fallback], `classify platform before changing its runner: ${fallback}`);
        if (runner.includes("matrix.runner")) {
          const entry = matrixEntries.find((value) => value.runner === candidate);
          assert.ok(entry, "runner must belong to a supported matrix entry");
          const target = entry.target ?? entry.platform;
          assert.ok(
            targetFallbacks[target],
            `classify target before changing its runner: ${target}`,
          );
          assert.equal(
            fallback,
            targetFallbacks[target],
            `${target} must retain its runner architecture`,
          );
        }
        if (file === "full-suite.yml" && start[1] === "suites") {
          assert.equal(fallback, "ubuntu-24.04", "Playwright 1.60 needs a supported Chromium host");
        }
        const primary =
          routes[fallback] === "CI_RUNNER_LINUX" && heavy[file]?.includes(start[1])
            ? "CI_RUNNER_LINUX_8_CORE"
            : routes[fallback];
        assert.equal(
          resolve(candidate, configured),
          configured[primary],
          `${start[1]} must preserve architecture and compute tier`,
        );
        const generalOnly = { ...configured, CI_RUNNER_LINUX_8_CORE: undefined };
        assert.equal(
          resolve(candidate, generalOnly),
          configured[routes[fallback]],
          `${start[1]} needs its platform fallback when the larger machine is unavailable`,
        );
        assert.equal(
          resolve(runner, configured, { runner: configured[primary] }),
          configured[primary],
        );
      }
    }
  });
}
