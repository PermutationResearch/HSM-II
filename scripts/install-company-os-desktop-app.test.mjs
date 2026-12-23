import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

if (process.platform !== "darwin") {
  console.log("SKIP: installer integration requires macOS signing and icon tools");
  process.exit(0);
}
const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const installer =
  process.env.COMPANY_OS_INSTALLER_TEST_SCRIPT ??
  join(root, "scripts/install-company-os-desktop-app.sh");
const fixture = mkdtempSync(join(tmpdir(), "company-os-installer-test-"));
try {
  const apps = join(fixture, "Applications");
  const runtime = join(fixture, "runtime-target");
  const rollbacks = join(fixture, "rollbacks");
  const app = join(apps, "Company OS.app");
  const rtkBinary = join(fixture, "rtk");
  const rtkLicense = join(fixture, "RTK-LICENSE");
  mkdirSync(app, { recursive: true });
  mkdirSync(join(runtime, "debug"), { recursive: true });
  writeFileSync(join(app, "previous-app"), "original app");
  writeFileSync(join(runtime, "debug/hsm_console"), "original runtime");
  writeFileSync(rtkBinary, "#!/bin/sh\nprintf 'rtk 0.49.0\\n'\n", { mode: 0o755 });
  writeFileSync(rtkLicense, "Apache-2.0 fixture");
  const env = {
    ...process.env,
    COMPANY_OS_USER_APPLICATIONS: apps,
    // Without this the installer files the fixture app among the real rollbacks in $HOME.
    COMPANY_OS_ROLLBACK_DIRECTORY: rollbacks,
    COMPANY_OS_RUNTIME_TARGET_DIR: runtime,
    COMPANY_OS_DESKTOP_BINARY: "/usr/bin/true",
    COMPANY_OS_CONSOLE_BINARY: "/usr/bin/true",
    COMPANY_OS_RTK_BINARY: rtkBinary,
    COMPANY_OS_RTK_LICENSE: rtkLicense,
    COMPANY_OS_DESKTOP_HELPER_BINARY: "/usr/bin/true",
    COMPANY_OS_DESKTOP_COMPUTER_CONTROL: "1",
    HSM_COMPANY_DESKTOP_COMPANY_ID: "11111111-2222-4333-8444-555555555555",
    HSM_COMPANY_DESKTOP_PRINCIPAL: "installer-test-operator",
    HSM_COMPANY_DESKTOP_STOP_FILE: join(fixture, "control.stop"),
    HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS: "20260901010000,20260902020000",
    HSM_COMPANY_API_BEARER: "fixture-secret-must-never-enter-plist",
  };
  const run = (args, overrides = {}) =>
    spawnSync("/bin/bash", [installer, ...args], {
      env: { ...env, ...overrides },
      encoding: "utf8",
    });
  assert.equal(run([]).status, 2, "default install must refuse overwrite");
  assert.equal(
    run(["--update"], { HSM_COMPANY_DESKTOP_PRINCIPAL: " " }).status,
    2,
    "blank principal must refuse enabled control before changing installation",
  );
  assert.equal(
    run(["--update"], { HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS: "all" }).status,
    2,
    "migration authorization must name exact versions before changing installation",
  );
  assert.equal(readFileSync(join(app, "previous-app"), "utf8"), "original app");

  const result = run(["--update"]);
  assert.equal(result.status, 0, result.stderr + result.stdout);
  const appBackup = readdirSync(rollbacks).find((name) => name.startsWith("Company OS.rollback-"));
  const runtimeBackup = readdirSync(join(runtime, "debug")).find((name) =>
    name.startsWith("hsm_console.rollback-"),
  );
  assert.ok(appBackup && runtimeBackup, "update must preserve both rollback components");
  assert.equal(readFileSync(join(rollbacks, appBackup, "previous-app"), "utf8"), "original app");
  assert.equal(readFileSync(join(runtime, "debug", runtimeBackup), "utf8"), "original runtime");
  const plistResult = spawnSync(
    "plutil",
    ["-convert", "json", "-o", "-", join(app, "Contents/Info.plist")],
    { encoding: "utf8" },
  );
  assert.equal(plistResult.status, 0, plistResult.stderr);
  const plist = JSON.parse(plistResult.stdout);
  assert.deepEqual(plist.LSEnvironment, {
    COMPANY_OS_DESKTOP_COMPUTER_CONTROL: "1",
    HSM_COMPANY_DESKTOP_HELPER_PATH: join(app, "Contents/Helpers/company-os-desktop-control"),
    HSM_COMPANY_DESKTOP_COMPANY_ID: env.HSM_COMPANY_DESKTOP_COMPANY_ID,
    HSM_COMPANY_DESKTOP_PRINCIPAL: env.HSM_COMPANY_DESKTOP_PRINCIPAL,
    HSM_COMPANY_DESKTOP_ALLOWED_BUNDLE_IDS: "com.apple.TextEdit",
    HSM_COMPANY_DESKTOP_STOP_FILE: env.HSM_COMPANY_DESKTOP_STOP_FILE,
    HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS: env.HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS,
  });
  assert.ok(
    !plistResult.stdout.includes(env.HSM_COMPANY_API_BEARER),
    "ambient credentials must not enter bundle",
  );
  assert.equal(
    readFileSync(join(app, "Contents/Resources/bin/rtk"), "utf8"),
    readFileSync(rtkBinary, "utf8"),
    "installed app must contain the verified RTK runtime",
  );
  assert.equal(
    readFileSync(join(app, "Contents/Resources/licenses/rtk/LICENSE"), "utf8"),
    readFileSync(rtkLicense, "utf8"),
    "installed app must carry the RTK license",
  );
  assert.equal(
    readFileSync(join(app, "Contents/Resources/company-os-stack/install.sh"), "utf8"),
    readFileSync(join(root, "install.sh"), "utf8"),
    "installed app must carry the canonical stack installer inside the signed bundle",
  );
  assert.equal(
    readFileSync(
      join(app, "Contents/Resources/company-os-stack/docker-compose.company-os.yml"),
      "utf8",
    ),
    readFileSync(join(root, "docker-compose.company-os.yml"), "utf8"),
    "installed app must carry the canonical stack definition",
  );

  const preservedUpdate = run(["--update"], {
    HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS: "",
  });
  assert.equal(preservedUpdate.status, 0, preservedUpdate.stderr + preservedUpdate.stdout);
  const preservedPlistResult = spawnSync(
    "plutil",
    ["-convert", "json", "-o", "-", join(app, "Contents/Info.plist")],
    { encoding: "utf8" },
  );
  assert.equal(preservedPlistResult.status, 0, preservedPlistResult.stderr);
  const preservedPlist = JSON.parse(preservedPlistResult.stdout);
  assert.equal(
    preservedPlist.LSEnvironment.HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS,
    env.HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS,
    "update must preserve the installed private-development migration authorization",
  );

  // Inject only the external rename failure; exercise the real cleanup handler.
  const bin = join(fixture, "bin");
  mkdirSync(bin);
  writeFileSync(
    join(bin, "mv"),
    '#!/bin/bash\ncase "$1" in */.company-os-install.*/Company\\ OS.app) exit 75;; esac\nexec /bin/mv "$@"\n',
    { mode: 0o755 },
  );
  writeFileSync(join(app, "rollback-marker"), "preserve current app");
  const currentRuntime = readFileSync(join(runtime, "debug/hsm_console"));
  const failed = run(["--update"], { PATH: `${bin}:${env.PATH}` });
  assert.equal(failed.status, 75, failed.stderr + failed.stdout);
  assert.equal(
    readFileSync(join(app, "rollback-marker"), "utf8"),
    "preserve current app",
    "failed publication must restore the previous app",
  );
  assert.deepEqual(
    readFileSync(join(runtime, "debug/hsm_console")),
    currentRuntime,
    "failed publication must restore the previous runtime",
  );
  console.log(
    "PASS: overwrite refusal, principal validation, signed control bundle, rollback backups, migration-authorization preservation, credential exclusion, failed-publication restoration",
  );
} finally {
  rmSync(fixture, { recursive: true, force: true });
}
