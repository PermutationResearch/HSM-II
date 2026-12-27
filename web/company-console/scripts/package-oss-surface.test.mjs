import assert from "node:assert/strict";
import {
  existsSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { packageOssSurface, verifyOssSurface } from "./package-oss-surface.mjs";

test("OSS surface package is deterministic, browser-runnable, and self-verifying", (t) => {
  const root = mkdtempSync(join(tmpdir(), "company-os-oss-package-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const standalone = join(root, "standalone");
  const first = join(root, "first");
  const second = join(root, "second");
  mkdirSync(join(standalone, ".next", "static"), { recursive: true });
  mkdirSync(join(standalone, "public"), { recursive: true });
  writeFileSync(join(standalone, "server.js"), "console.log('browser surface')\n");
  writeFileSync(join(standalone, ".next", "static", "app.js"), "asset\n");
  writeFileSync(join(standalone, "public", "icon.svg"), "<svg/>\n");
  symlinkSync("public", join(standalone, "assets"), "dir");
  const license = join(root, "LICENSE");
  writeFileSync(license, "Apache-2.0 fixture\n");

  const options = {
    standaloneDir: standalone,
    licensePath: license,
    version: "1.2.3",
    sourceUrl: "https://github.com/PermutationResearch/HSM-II",
  };
  assert.throws(
    () => packageOssSurface({ ...options, outputDir: standalone }),
    /refusing OSS package output path that contains its source/,
  );
  assert.equal(existsSync(join(standalone, "server.js")), true);
  const manifestA = packageOssSurface({ ...options, outputDir: first });
  const manifestB = packageOssSurface({ ...options, outputDir: second });

  assert.deepEqual(manifestA.files, manifestB.files);
  assert.equal(manifestA.schema, "hsm.company_os_oss_surface.v1");
  assert.equal(manifestA.surface, "browser");
  assert.equal(manifestA.entrypoint, "server.js");
  assert.equal(manifestA.license, "Apache-2.0");
  assert.equal(verifyOssSurface(first).ok, true);
  assert.match(readFileSync(join(first, "README.md"), "utf8"), /http:\/\/127\.0\.0\.1/);

  writeFileSync(join(first, "server.js"), "tampered\n");
  const verification = verifyOssSurface(first);
  assert.equal(verification.ok, false);
  assert.deepEqual(verification.mismatches, ["server.js"]);

  const icons = manifestA.files.filter((file) => file.path.endsWith("icon.svg"));
  assert.deepEqual(
    icons.map((file) => file.path),
    ["assets/icon.svg", "public/icon.svg"],
  );
  assert.equal(icons[0].sha256, icons[1].sha256);
  writeFileSync(join(second, "public", "icon.svg"), "<bad/>\n");
  assert.deepEqual(verifyOssSurface(second).mismatches, ["assets/icon.svg", "public/icon.svg"]);
  assert.equal(readFileSync(join(standalone, "public", "icon.svg"), "utf8"), "<svg/>\n");
});
