// Run the actual workspace binary on both fixtures without a nested Cargo build.
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { migrations } from "./company-os-integrate.mjs";
import { verifyPostgres } from "./company-os-integration-postgres.mjs";

const runtime = "governed analytics HTTP";
const expected = "test result: ok. 51 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;";

export function assertComplete(output) {
  const results = output.split("\n").filter((line) => line.startsWith("test result:"));
  if (results.length !== 1 || !results[0].startsWith(expected)) {
    throw new Error("Expected all 51 governed analytics cases to pass without filtering");
  }
}

async function run(binary, args) {
  const checkout = fileURLToPath(new URL("../", import.meta.url));
  const out = mkdtempSync(join(process.env.RUNNER_TEMP || tmpdir(), "governed-analytics-"));
  const dir = join(checkout, "migrations");
  const rows = migrations(dir);
  const checks = [
    {
      kind: "build",
      name: "readonly column capabilities",
      argv: [
        "psql",
        "-Xq",
        "-v",
        "ON_ERROR_STOP=1",
        "-f",
        "tests/fixtures/governed_analytics_readonly_capabilities.sql",
      ],
    },
    {
      kind: "runtime",
      name: runtime,
      timeout_ms: 660_000,
      // The cases temporarily set process-wide credentials and deployment profiles.
      argv: [
        "env",
        "RUST_MIN_STACK=8388608",
        `HSM_GOVERNED_ANALYTICS_TEST_ARTIFACT_DIR=${join(out, "tool-evidence")}`,
        resolve(binary),
        ...args,
        "--test-threads=1",
      ],
    },
  ];
  const pending = new Set(
    ["fresh", "upgrade"].map((kind) => `integration_${kind} runtime: ${runtime}`),
  );
  await verifyPostgres({
    checkout,
    out,
    manifest: { base: "HEAD", baseline: rows, migrations: rows },
    checks,
    gate({ name, status, log }) {
      if (status === "passed" && pending.delete(name)) {
        const output = readFileSync(log, "utf8");
        assertComplete(output);
        process.stdout.write(output);
      }
    },
    assertUnchanged() {
      if (JSON.stringify(migrations(dir)) !== JSON.stringify(rows)) {
        throw new Error("Migration bytes changed during governed analytics acceptance");
      }
    },
  });
  if (pending.size)
    throw new Error(`Missing governed analytics results: ${[...pending].join(", ")}`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  await run(process.argv[2], process.argv.slice(3));
}
