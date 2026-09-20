#!/usr/bin/env node

import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { createReadStream, lstatSync, mkdirSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";

function fail(message) {
  throw new Error(message);
}

function parseOptions(arguments_) {
  if (arguments_.includes("--help")) {
    console.log("Usage: company-os-desktop-arm64-release-candidate.mjs --app PATH --dmg PATH --tarball PATH --expected-team-id TEAMID --timestamp RFC3339 --output PATH");
    process.exit(0);
  }
  const accepted = new Set(["--app", "--dmg", "--tarball", "--expected-team-id", "--timestamp", "--output"]);
  const values = new Map();
  for (let index = 0; index < arguments_.length; index += 2) {
    const name = arguments_[index];
    const value = arguments_[index + 1];
    if (!accepted.has(name) || !value || value.startsWith("--") || values.has(name)) {
      fail(`invalid or duplicate option: ${name ?? "<missing>"}`);
    }
    values.set(name, value);
  }
  for (const name of accepted) {
    if (!values.has(name)) fail(`missing required option: ${name}`);
  }
  return Object.fromEntries([...values].map(([name, value]) => [name.slice(2), value]));
}

function existing(path, kind) {
  const stat = lstatSync(path);
  if (stat.isSymbolicLink()) fail(`${kind} must not be a symbolic link: ${path}`);
  if (kind === "app" ? !stat.isDirectory() : !stat.isFile()) {
    fail(`${kind} has the wrong filesystem type: ${path}`);
  }
}

function command(name, arguments_, label) {
  const result = spawnSync(name, arguments_, { encoding: "utf8", maxBuffer: 1024 * 1024 });
  if (result.error) fail(`${label} could not run: ${result.error.message}`);
  if (result.status !== 0) {
    const detail = `${result.stderr ?? ""}${result.stdout ?? ""}`.trim();
    fail(`${label} failed${detail ? `: ${detail}` : ""}`);
  }
  return `${result.stdout ?? ""}${result.stderr ?? ""}`;
}

function plistValue(plist, key) {
  return command("plutil", ["-extract", key, "raw", "-o", "-", plist], `read ${key}`).trim();
}

async function sha256(path) {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest("hex");
}

async function main() {
  const options = parseOptions(process.argv.slice(2));
  const app = resolve(options.app);
  const dmg = resolve(options.dmg);
  const tarball = resolve(options.tarball);
  const output = resolve(options.output);
  const expectedTeamId = options["expected-team-id"];
  if (!/^[A-Z0-9]{10}$/.test(expectedTeamId)) fail("expected Apple Team ID must be 10 uppercase alphanumeric characters");
  const timestamp = options.timestamp;
  if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{3})?Z$/.test(timestamp) || Number.isNaN(Date.parse(timestamp))) {
    fail("timestamp must be an RFC3339 UTC timestamp");
  }
  existing(app, "app");
  existing(dmg, "dmg");
  existing(tarball, "tarball");

  const plist = join(app, "Contents", "Info.plist");
  const bundleId = plistValue(plist, "CFBundleIdentifier");
  const version = plistValue(plist, "CFBundleShortVersionString");
  const executableName = plistValue(plist, "CFBundleExecutable");
  if (bundleId !== "com.hsmii.companyos.desktop") fail(`unexpected bundle identifier: ${bundleId}`);
  if (!/^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(version)) fail(`invalid bundle version: ${version}`);
  if (executableName !== "company-os-desktop") fail(`unexpected bundle executable: ${executableName}`);
  const executable = join(app, "Contents", "MacOS", executableName);
  existing(executable, "executable");
  existing(join(app, "Contents", "Resources", "company-os-stack", "install.sh"), "stack installer");
  existing(
    join(app, "Contents", "Resources", "company-os-stack", "docker-compose.company-os.yml"),
    "stack definition",
  );

  const architectures = command("lipo", ["-archs", executable], "inspect executable architectures").trim().split(/\s+/);
  if (architectures.length !== 1 || architectures[0] !== "arm64") {
    fail(`candidate executable must contain only arm64, got: ${architectures.join(" ")}`);
  }

  command("codesign", ["--verify", "--deep", "--strict", "--verbose=4", app], "verify Developer ID signature");
  const signature = command("codesign", ["-dv", "--verbose=4", app], "inspect Developer ID signature");
  const teamId = signature.match(/^TeamIdentifier=(.+)$/m)?.[1]?.trim();
  if (teamId !== expectedTeamId) {
    fail(`TeamIdentifier ${teamId ?? "<missing>"} does not match expected ${expectedTeamId}`);
  }
  if (!/^Authority=Developer ID Application:/m.test(signature)) {
    fail("signature is not a Developer ID Application signature");
  }

  const gatekeeper = command(
    "spctl",
    ["--assess", "--type", "execute", "--verbose=4", app],
    "assess app with Gatekeeper",
  );
  if (!/accepted/i.test(gatekeeper) || !/source=Notarized Developer ID/i.test(gatekeeper)) {
    fail("Gatekeeper did not identify the app as an accepted Notarized Developer ID candidate");
  }
  command("xcrun", ["stapler", "validate", app], "validate stapled app ticket");
  command("hdiutil", ["verify", dmg], "verify disk image");
  command("xcrun", ["stapler", "validate", dmg], "validate stapled disk-image ticket");
  const archiveEntries = command("tar", ["-tzf", tarball], "inspect update archive").split("\n");
  for (const required of [
    "Company OS.app/Contents/MacOS/company-os-desktop",
    "Company OS.app/Contents/Resources/company-os.icns",
    "Company OS.app/Contents/Resources/company-os-stack/install.sh",
    "Company OS.app/Contents/Resources/company-os-stack/docker-compose.company-os.yml",
    "Company OS.app/Contents/Info.plist",
  ]) {
    if (!archiveEntries.includes(required)) fail(`update archive is missing ${required}`);
  }

  const evidence = {
    schema: "hsm.company_os.desktop_arm64_release_candidate.v1",
    ok: true,
    product: "Company OS Desktop",
    platform: "macos-arm64",
    version,
    bundle_id: bundleId,
    team_id: teamId,
    verified_at: timestamp,
    artifacts: {
      dmg: { file: basename(dmg), size_bytes: statSync(dmg).size, sha256: await sha256(dmg) },
      tarball: { file: basename(tarball), size_bytes: statSync(tarball).size, sha256: await sha256(tarball) },
    },
    checks: [
      "bundle_contract",
      "arm64_executable",
      "developer_id_signature",
      "gatekeeper_notarization",
      "stapled_app",
      "verified_dmg",
      "stapled_dmg",
      "update_archive",
    ],
  };
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, `${JSON.stringify(evidence, null, 2)}\n`, { mode: 0o600 });
  console.log(`Company OS Desktop arm64 release candidate verified: ${output}`);
}

main().catch((error) => {
  console.error(`desktop arm64 release candidate: ${error.message}`);
  process.exitCode = 1;
});
