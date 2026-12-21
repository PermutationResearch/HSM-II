import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, relative, resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const installer = join(root, "scripts", "install-hsm-agent.sh");
const workflowPath = join(root, ".github", "workflows", "hsm-agent-release.yml");
const catalogPath = join(root, "docs", "company-os", "BINARY_CONSOLIDATION_CATALOG.json");
const inventoryPath = join(root, "docs", "company-os", "AUTHORITATIVE_RUNTIME_INVENTORY.md");
const version = "0.1.0";

function platformName() {
  const os = { darwin: "darwin", linux: "linux" }[process.platform];
  const arch = { arm64: "arm64", x64: "x86_64" }[process.arch];
  assert.ok(os && arch, `unsupported contract-test host: ${process.platform}/${process.arch}`);
  return `${os}-${arch}`;
}

function fixture(t) {
  const rootDir = mkdtempSync(join(tmpdir(), "hsm-agent-release-contract-"));
  t.after(() => rmSync(rootDir, { recursive: true, force: true }));
  const stage = join(rootDir, "stage");
  mkdirSync(stage);
  const payload = join(stage, "hsm_agent");
  writeFileSync(
    payload,
    "#!/bin/sh\nprintf 'fixture must not execute during install\\n' >&2\nexit 97\n",
  );
  chmodSync(payload, 0o755);

  const archiveName = `hsm_agent-${version}-${platformName()}.tar.gz`;
  const archive = join(rootDir, archiveName);
  const packed = spawnSync("tar", ["-czf", archive, "-C", stage, "hsm_agent"], {
    encoding: "utf8",
  });
  assert.equal(packed.status, 0, packed.stderr);

  const digest = createHash("sha256").update(readFileSync(archive)).digest("hex");
  const checksums = join(rootDir, "SHA256SUMS");
  writeFileSync(checksums, `${digest}  ${archiveName}\n`);
  return { archive, checksums, rootDir };
}

function runInstaller(args, env = {}) {
  return spawnSync("bash", [installer, ...args], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, ...env },
  });
}

test("installer requires an explicit version and destination", (t) => {
  const isolatedHome = mkdtempSync(join(tmpdir(), "hsm-agent-home-"));
  t.after(() => rmSync(isolatedHome, { recursive: true, force: true }));

  const result = runInstaller([], { HOME: isolatedHome });

  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /--version/);
  assert.match(result.stderr, /--prefix|--bin-dir/);
  assert.equal(existsSync(join(isolatedHome, ".cargo", "bin", "hsm_agent")), false);
});

test("installer verifies a local archive and installs without executing it", (t) => {
  const { archive, checksums, rootDir } = fixture(t);
  const prefix = join(rootDir, "explicit-prefix");

  const result = runInstaller([
    "--version",
    version,
    "--prefix",
    prefix,
    "--archive",
    archive,
    "--checksums",
    checksums,
  ]);

  assert.equal(result.status, 0, result.stderr);
  const installed = join(prefix, "bin", "hsm_agent");
  assert.equal(readFileSync(installed, "utf8").includes("exit 97"), true);
  assert.match(result.stdout, new RegExp(installed.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
});

test("checksum failure leaves an existing destination untouched", (t) => {
  const { archive, checksums, rootDir } = fixture(t);
  const binDir = join(rootDir, "explicit-bin");
  mkdirSync(binDir);
  const installed = join(binDir, "hsm_agent");
  writeFileSync(installed, "keep-existing\n");
  writeFileSync(checksums, `${"0".repeat(64)}  ${basename(archive)}\n`);

  const result = runInstaller([
    "--version",
    version,
    "--bin-dir",
    binDir,
    "--archive",
    archive,
    "--checksums",
    checksums,
    "--force",
  ]);

  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /checksum/i);
  assert.equal(readFileSync(installed, "utf8"), "keep-existing\n");
});

test("release workflow builds versioned platform archives and publishes provenance", () => {
  const workflow = readFileSync(workflowPath, "utf8");

  assert.match(workflow, /hsm-agent-v\*/);
  assert.doesNotMatch(workflow, /^\s*-\s*["']?v\*/m);
  assert.match(workflow, /cargo build --locked --release -p hsm-agent-cli --bin hsm_agent/);
  for (const platform of ["linux-x86_64", "linux-arm64", "darwin-x86_64", "darwin-arm64"]) {
    assert.match(workflow, new RegExp(platform));
  }
  assert.match(
    workflow,
    /runner: \$\{\{ vars\.CI_RUNNER_MACOS_INTEL \|\| 'macos-15-intel' \}\}\s+target: x86_64-apple-darwin\s+platform: darwin-x86_64/,
  );
  assert.match(
    workflow,
    /runner: \$\{\{ vars\.CI_RUNNER_MACOS_ARM64 \|\| 'macos-15' \}\}\s+target: aarch64-apple-darwin\s+platform: darwin-arm64/,
  );
  assert.doesNotMatch(workflow, /runner: .*macos-(?:13|14)\b/);
  assert.match(workflow, /hsm_agent-\$\{VERSION\}-\$\{PLATFORM\}\.tar\.gz/);
  assert.match(workflow, /SHA256SUMS/);
  assert.match(
    workflow,
    /uses: actions\/attest-build-provenance@e8998f949152b193b063cb0ec769d69d929409be # v2\s+with:\s+subject-checksums: dist\/SHA256SUMS/,
  );
  assert.match(workflow, /SHA256SUMS\.intoto\.jsonl/);
  assert.match(workflow, /node --test scripts\/hsm-agent-release-contract\.test\.mjs/);
  assert.match(workflow, /install-hsm-agent\.sh[\s\S]*--prefix/);
});

test("installer downloads only a prebuilt binary release", () => {
  const source = readFileSync(installer, "utf8");

  assert.match(source, /PermutationResearch\/HSM-II\/releases\/download\/hsm-agent-v/);
  assert.doesNotMatch(
    source,
    /rustup|cargo install|brew install|apt(?:-get)? install|\.cargo\/bin/,
  );
  assert.doesNotMatch(source, /eval\s|bash\s+-c|sh\s+-c/);
});

test("catalog keeps exact binary cardinality and nine families while assigning distribution roles", () => {
  const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
  const expectedTargets = [
    "canonical",
    "daemon",
    "api",
    "eval",
    "ops",
    "research",
    "demo",
    "legacy",
    "consolidate",
  ];

  assert.equal(catalog.binary_count, catalog.binaries.length);
  assert.equal(catalog.target_count, 9);
  assert.deepEqual(catalog.targets, expectedTargets);
  assert.equal(
    new Set(catalog.binaries.map(({ source_path }) => source_path)).size,
    catalog.binary_count,
  );
  assert.equal(
    new Set(catalog.binaries.map((bin) => [bin.package, bin.cargo_target].join("/"))).size,
    catalog.binary_count,
  );

  const minimal = catalog.binaries.find(({ file }) => file === "hsm_agent.rs");
  const product = catalog.binaries.find(({ file }) => file === "hsm_console.rs");
  assert.equal(minimal.target, "api");
  assert.equal(minimal.role, "canonical-minimal");
  assert.equal(product.target, "canonical");
  assert.equal(product.role, "canonical-product");
  assert.equal(catalog.binaries.filter(({ target }) => target === "canonical").length, 1);
});

test("catalog remains in exact parity with Cargo binary metadata", () => {
  const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
  const result = spawnSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  });
  assert.equal(result.status, 0, result.stderr);

  const metadata = JSON.parse(result.stdout);
  const cargoBins = metadata.packages
    .flatMap((pkg) =>
      pkg.targets
        .filter(({ kind }) => kind.includes("bin"))
        .map(({ name, src_path }) => [
          pkg.name,
          name,
          relative(metadata.workspace_root, src_path),
          basename(src_path),
        ]),
    )
    .sort();
  const catalogBins = catalog.binaries
    .map((bin) => [bin.package, bin.cargo_target, bin.source_path, bin.file])
    .sort();
  assert.deepEqual(catalogBins, cargoBins);
});

test("inventory distinguishes the minimal distribution from Company OS authority", () => {
  const inventory = readFileSync(inventoryPath, "utf8");

  assert.match(inventory, /`hsm_agent`[^\n]*`canonical-minimal`/);
  assert.match(inventory, /`hsm_console`[^\n]*canonical Company OS product/);
  assert.match(inventory, /does not create a tenth[^\n]*family/i);
  assert.match(inventory, /does not install Rust[^\n]*runtime/i);
});
