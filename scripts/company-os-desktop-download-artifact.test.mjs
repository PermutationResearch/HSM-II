import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const publisher = readFileSync(resolve(root, "scripts/company-os-desktop-download-artifact.sh"), "utf8");

test("desktop publication is gated by candidate, lifecycle, SBOM, and release evidence", () => {
  assert.match(publisher, /--verify-only/);
  assert.match(publisher, /unknown option:/);
  assert.match(publisher, /company-os-desktop-arm64-release-candidate\.mjs/);
  assert.match(publisher, /--expected-team-id "\$COMPANY_OS_EXPECTED_TEAM_ID"/);
  assert.match(publisher, /--output "\$EVIDENCE"/);
  assert.match(publisher, /cp "\$EVIDENCE" "\$OUT\/\$evidence_file"/);
  assert.match(publisher, /company-os-desktop-sbom\.mjs/);
  assert.match(publisher, /COMPANY_OS_DESKTOP_LIFECYCLE_EVIDENCE/);
  assert.match(publisher, /COMPANY_OS_DESKTOP_SOURCE_MANIFEST/);
  assert.match(publisher, /company-os-desktop-release-manifest\.mjs/);
  assert.match(publisher, /cp "\$RELEASE_MANIFEST" "\$OUT\/\$release_file"/);
  assert.match(publisher, /shasum -a 256/);
  assert.match(publisher, /cp "\$CHECKSUMS" "\$OUT\/\$checksums_file"/);
  assert.doesNotMatch(publisher, /signed="false"; \[\[ -n "\$\{CODESIGN_IDENTITY:-\}" \]\] && signed="true"/);
  assert.doesNotMatch(publisher, /notarized="false"; \[\[ -n "\$\{NOTARY_KEY_PATH:-\}" \]\] && notarized="true"/);
});
