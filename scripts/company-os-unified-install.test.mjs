import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const installer = join(root, "install.sh");

function executable(path, body) {
  writeFileSync(path, `#!/usr/bin/env bash\nset -euo pipefail\n${body}\n`, { mode: 0o755 });
}

test("one command installs a published verified desktop with the stack", () => {
  const fixture = mkdtempSync(join(tmpdir(), "company-os-unified-install-"));
  try {
    const bin = join(fixture, "bin");
    const sourceApp = join(fixture, "source", "Company OS.app");
    const manifest = join(fixture, "manifest.json");
    const dmg = join(fixture, "company-os-desktop-0.2.1-macos-arm64.dmg");
    const installDir = join(fixture, "install");
    const applications = join(fixture, "Applications");
    const openLog = join(fixture, "open.log");
    mkdirSync(join(sourceApp, "Contents", "MacOS"), { recursive: true });
    mkdirSync(bin, { recursive: true });
    writeFileSync(join(sourceApp, "Contents", "MacOS", "company-os-desktop"), "verified app", { mode: 0o755 });
    writeFileSync(dmg, "verified dmg");
    const digest = createHash("sha256").update(readFileSync(dmg)).digest("hex");
    writeFileSync(manifest, `${JSON.stringify({
      schema: "hsm.company_os.desktop_download_manifest.v1",
      product: "Company OS Desktop",
      published: true,
      version: "0.2.1",
      platform: "macos-arm64",
      file: "company-os-desktop-0.2.1-macos-arm64.dmg",
      sha256: digest,
      signed: true,
      notarized: true,
      team_id: "TEAM123456",
    })}\n`);

    executable(join(bin, "uname"), '[[ "$1" == "-s" ]] && printf "Darwin\\n" || printf "arm64\\n"');
    const dockerLog = join(fixture, "docker.log");
    executable(join(bin, "docker"), `
printf '%s\\n' "$*" >>"$FIXTURE_DOCKER_LOG"
if [[ " $* " == *" compose "* && " $* " == *" ps -q api "* ]]; then printf "api-id\\n"; fi
exit 0`);
    executable(join(bin, "curl"), `
out=""; url=""
while (($#)); do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    -H) shift 2 ;;
    -*) shift ;;
    *) url="$1"; shift ;;
  esac
done
if [[ -n "$out" && "$out" != "/dev/null" ]]; then
  case "$url" in
    *manifest.json) cp "$FIXTURE_MANIFEST" "$out" ;;
    *.dmg) cp "$FIXTURE_DMG" "$out" ;;
    *) : >"$out" ;;
  esac
else
  printf '{"postgres_ok":true,"postgres_configured":true}\\n'
fi`);
    executable(join(bin, "hdiutil"), `
if [[ "$1" == "attach" ]]; then
  mount=""
  while (($#)); do [[ "$1" == "-mountpoint" ]] && { mount="$2"; break; }; shift; done
  mkdir -p "$mount"
  cp -R "$FIXTURE_APP" "$mount/Company OS.app"
fi`);
    executable(join(bin, "codesign"), `
if [[ -n "\${FAIL_COPIED_SIGNATURE:-}" && " $* " == *"$HSMII_USER_APPLICATIONS/.company-os-install."* ]]; then exit 74; fi
if [[ " $* " == *" -dv "* ]]; then
  printf 'Authority=Developer ID Application: Company OS Test\\nTeamIdentifier=TEAM123456\\n' >&2
fi`);
    executable(join(bin, "spctl"), "exit 0");
    executable(join(bin, "xcrun"), "exit 0");
    executable(join(bin, "ditto"), 'cp -R "$1" "$2"');
    executable(join(bin, "open"), 'printf "%s\\n" "$*" >"$FIXTURE_OPEN_LOG"');

    const result = spawnSync("bash", [
      installer,
      "--dir", installDir,
      "--profile", "dev",
      "--image", "company-os:test",
      "--desktop", "on",
      "--desktop-manifest", "https://downloads.invalid/manifest.json",
    ], {
      cwd: root,
      encoding: "utf8",
      env: {
        ...process.env,
        PATH: `${bin}:${process.env.PATH ?? ""}`,
        HSMII_USER_APPLICATIONS: applications,
        FIXTURE_MANIFEST: manifest,
        FIXTURE_DMG: dmg,
        FIXTURE_APP: sourceApp,
        FIXTURE_DOCKER_LOG: dockerLog,
        FIXTURE_OPEN_LOG: openLog,
        CI: "1",
      },
    });
    assert.equal(result.status, 0, result.stderr || result.stdout);
    assert.equal(
      readFileSync(join(applications, "Company OS.app", "Contents", "MacOS", "company-os-desktop"), "utf8"),
      "verified app",
    );
    assert.match(result.stdout, /Installed Company OS Desktop/);
    assert.equal(readFileSync(openLog, "utf8").trim(), join(applications, "Company OS.app"),
      "a verified desktop install must open the canonical app instead of a browser setup surface");
    assert.ok(readFileSync(join(installDir, ".env"), "utf8").includes("COMPANY_OS_PROFILE=dev"));

    const failedUpgrade = spawnSync("bash", [
      installer,
      "--upgrade",
      "--dir", installDir,
      "--profile", "dev",
      "--image", "company-os:test-next",
      "--no-open",
      "--desktop", "on",
      "--desktop-manifest", "https://downloads.invalid/manifest.json",
    ], {
      cwd: root,
      encoding: "utf8",
      env: {
        ...process.env,
        PATH: `${bin}:${process.env.PATH ?? ""}`,
        HSMII_USER_APPLICATIONS: applications,
        FIXTURE_MANIFEST: manifest,
        FIXTURE_DMG: dmg,
        FIXTURE_APP: sourceApp,
        FIXTURE_DOCKER_LOG: dockerLog,
        FAIL_COPIED_SIGNATURE: "1",
        CI: "1",
      },
    });
    assert.notEqual(failedUpgrade.status, 0);
    assert.match(failedUpgrade.stderr, /stack was rolled back/);
    assert.equal(
      readFileSync(join(applications, "Company OS.app", "Contents", "MacOS", "company-os-desktop"), "utf8"),
      "verified app",
      "a failed desktop upgrade must preserve the installed app",
    );
    assert.match(readFileSync(dockerLog, "utf8"), /up -d --no-build/, "failed upgrade restores the previous stack configuration");
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
});

test("unpublished desktop manifest leaves the stack-only path available", () => {
  const source = readFileSync(installer, "utf8");
  const launcher = readFileSync(join(root, "scripts", "company-os"), "utf8");
  assert.match(source, /published.*!= "true"/s);
  assert.match(source, /Desktop release is not published yet; installing the Company OS stack only/);
  assert.match(source, /--upgrade/);
  assert.match(source, /--rollback/);
  assert.match(source, /--uninstall/);
  assert.match(source, /--purge/);
  assert.match(launcher, /install\)/);
  assert.match(launcher, /upgrade\|rollback\|uninstall\|purge/);
  assert.match(launcher, /"\$ROOT\/install\.sh" "--\$action"/);
});
