import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { bootstrapCompanion } from "./bootstrap.js";

const packageVersion = JSON.parse(
  readFileSync(join(import.meta.dirname, "..", "package.json"), "utf8"),
) as { version: string };

test("companion bootstrap invokes the installer profile and verifies ledger health", async () => {
  const root = mkdtempSync(join(tmpdir(), "companyos-bootstrap-"));
  const installer = join(root, "installer.sh");
  const marker = join(root, "args.txt");
  writeFileSync(
    installer,
    `#!/usr/bin/env bash\n# HSM-II Company OS installer test double.\nprintf '%s\\n' "$COMPANY_OS_IMAGE" "$@" > "${marker}"\n`,
    "utf8",
  );

  const previousImage = process.env.COMPANY_OS_IMAGE;
  delete process.env.COMPANY_OS_IMAGE;

  try {
    const result = await bootstrapCompanion({
      installer,
      installDir: join(root, "install"),
      openBrowser: false,
      apiBase: "http://127.0.0.1:43847",
      fetchImpl: async () =>
        new Response(JSON.stringify({ postgres_ok: true }), {
          headers: { "content-type": "application/json" },
        }),
    });

    assert.equal(result.api_base, "http://127.0.0.1:43847");
    assert.deepEqual(readFileSync(marker, "utf8").trim().split("\n"), [
      `ghcr.io/permutationresearch/company-os:${packageVersion.version}`,
      "--dir",
      join(root, "install"),
      "--profile",
      "companion",
      "--no-open",
    ]);
  } finally {
    if (previousImage === undefined) delete process.env.COMPANY_OS_IMAGE;
    else process.env.COMPANY_OS_IMAGE = previousImage;
  }
});

test("package build carries immutable installer, Compose, and quality-pack assets", () => {
  const assets = join(import.meta.dirname, "..", "dist", "assets");
  const installer = join(assets, "install.sh");
  const compose = join(assets, "docker-compose.company-os.yml");
  const qualityPack = join(assets, "company-os-quality-pack.v1.json");

  assert.equal(existsSync(installer), true);
  assert.equal(existsSync(compose), true);
  assert.equal(existsSync(qualityPack), true);
  assert.match(readFileSync(installer, "utf8"), /HSM-II Company OS installer/);
  assert.match(readFileSync(compose, "utf8"), /^name: company-os$/m);
  const qualityPackBody = JSON.parse(readFileSync(qualityPack, "utf8"));
  assert.equal(qualityPackBody.schema, "hsm.company_os_quality_pack.v1");
  assert.equal(qualityPackBody.readOnly, true);
});
