import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const verifier = join(root, "scripts", "company-os-desktop-arm64-release-candidate.mjs");

function executable(path, body) {
  writeFileSync(path, `#!/bin/sh\nset -eu\n${body}\n`);
  chmodSync(path, 0o755);
}

function fixture() {
  const scratch = mkdtempSync(join(tmpdir(), "company-os-arm64-candidate-"));
  const app = join(scratch, "Company OS.app");
  const macos = join(app, "Contents", "MacOS");
  const resources = join(app, "Contents", "Resources");
  const bin = join(scratch, "bin");
  mkdirSync(macos, { recursive: true });
  mkdirSync(resources, { recursive: true });
  mkdirSync(join(resources, "company-os-stack"), { recursive: true });
  mkdirSync(bin);
  writeFileSync(join(macos, "company-os-desktop"), "arm64 Mach-O fixture", { mode: 0o755 });
  writeFileSync(join(resources, "company-os.icns"), "icns fixture");
  writeFileSync(join(resources, "company-os-stack", "install.sh"), "#!/bin/bash\n", { mode: 0o755 });
  writeFileSync(
    join(resources, "company-os-stack", "docker-compose.company-os.yml"),
    "services: {}\n",
  );
  writeFileSync(join(app, "Contents", "Info.plist"), "plist fixture");
  const dmg = join(scratch, "company-os-desktop-0.1.0-macos-arm64.dmg");
  const tarball = join(scratch, "company-os-desktop-0.1.0-macos-arm64-app.tar.gz");
  writeFileSync(dmg, "notarized dmg fixture");
  const archived = spawnSync("tar", ["-czf", tarball, "-C", scratch, "Company OS.app"], { encoding: "utf8" });
  assert.equal(archived.status, 0, archived.stderr);

  executable(join(bin, "lipo"), 'printf "arm64\\n"');
  executable(join(bin, "plutil"), `
case "$2" in
  CFBundleIdentifier) printf "com.hsmii.companyos.desktop\\n" ;;
  CFBundleShortVersionString) printf "0.1.0\\n" ;;
  CFBundleExecutable) printf "company-os-desktop\\n" ;;
  *) exit 2 ;;
esac`);
  executable(join(bin, "codesign"), `
case " $* " in
  *" -dv "*)
    printf "Authority=Developer ID Application: Company OS Test\\n" >&2
    printf "TeamIdentifier=TEAM123456\\n" >&2
    ;;
esac`);
  executable(join(bin, "spctl"), 'printf "accepted\\nsource=Notarized Developer ID\\n" >&2');
  executable(join(bin, "xcrun"), 'printf "The validate action worked!\\n"');
  executable(join(bin, "hdiutil"), 'printf "verified\\n"');

  return { scratch, app, dmg, tarball, bin, output: join(scratch, "evidence.json") };
}

function verify(candidate, team = "TEAM123456") {
  return spawnSync(process.execPath, [
    verifier,
    "--app", candidate.app,
    "--dmg", candidate.dmg,
    "--tarball", candidate.tarball,
    "--expected-team-id", team,
    "--timestamp", "2026-09-20T00:00:00Z",
    "--output", candidate.output,
  ], {
    encoding: "utf8",
    env: { ...process.env, PATH: `${candidate.bin}:/usr/bin:/bin` },
  });
}

test("records evidence only for a signed notarized arm64 candidate", () => {
  const candidate = fixture();
  try {
    const result = verify(candidate);
    assert.equal(result.status, 0, result.stderr || result.stdout);
    const evidence = JSON.parse(readFileSync(candidate.output, "utf8"));
    assert.equal(evidence.schema, "hsm.company_os.desktop_arm64_release_candidate.v1");
    assert.equal(evidence.ok, true);
    assert.equal(evidence.platform, "macos-arm64");
    assert.equal(evidence.version, "0.1.0");
    assert.equal(evidence.team_id, "TEAM123456");
    assert.equal(evidence.verified_at, "2026-09-20T00:00:00Z");
    assert.match(evidence.artifacts.dmg.sha256, /^[0-9a-f]{64}$/);
    assert.match(evidence.artifacts.tarball.sha256, /^[0-9a-f]{64}$/);
    assert.deepEqual(evidence.checks, [
      "bundle_contract",
      "arm64_executable",
      "developer_id_signature",
      "gatekeeper_notarization",
      "stapled_app",
      "verified_dmg",
      "stapled_dmg",
      "update_archive",
    ]);
  } finally {
    rmSync(candidate.scratch, { recursive: true, force: true });
  }
});

test("refuses a candidate signed by a different Apple team", () => {
  const candidate = fixture();
  try {
    const result = verify(candidate, "OTHER12345");
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /TeamIdentifier.*TEAM123456.*OTHER12345/);
  } finally {
    rmSync(candidate.scratch, { recursive: true, force: true });
  }
});
