import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  mkdtempSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./release-macos.sh", import.meta.url));
const identity = "Developer ID Application: Fixture Only (TEST)";
const profile = "fixture profile";
const options = ["--identity", identity, "--keychain-profile", profile];

// This is the entire PATH, even on a Mac with Xcode installed. The fixture
// records exact argument boundaries and represents the ticket with a marker.
const driver = `#!/bin/bash
set -eu
tool=\${0##*/}
printf '%s' "$tool" >> "$LOG"
printf '\\t%s' "$@" >> "$LOG"
printf '\\n' >> "$LOG"
case "$tool" in
  uname) echo "$PLATFORM" ;;
  ditto)
    if [ "$1" = -c ]; then
      if [ -f "$5/ticket" ]; then echo stapled; else echo unsigned-ticket; fi > "$6"
    else
      cp -R "$1" "$2"
    fi ;;
  codesign)
    if [ "$1" = --force ]; then
      [ "$FAIL" != sign ] || exit 8
      if [ -f "$9" ]; then echo signed > "$9"; fi
    fi ;;
  xcrun)
    case "$1 $2" in
      "notarytool submit") [ -f "$3" ]; echo "$STATUS" ;;
      "stapler staple") echo ticket > "$3/ticket" ;;
      "stapler validate") [ -f "$3/ticket" ]; [ "$FAIL" != validate ] ;;
      *) exit 7 ;;
    esac ;;
  plutil) read -r status < "$6"; echo "$status" ;;
  spctl) [ "$FAIL" != assess ] ;;
  *) exit 6 ;;
esac
`;

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "bt-release-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const bin = join(root, "bin");
  const work = join(root, "my build");
  const source = join(work, "Blood Terminal.app");
  const deliverable = join(work, "Blood Terminal.zip");
  const log = join(root, "calls");
  mkdirSync(bin);
  mkdirSync(join(source, "Contents/MacOS"), { recursive: true });
  for (const exe of ["bterm", "keep", "look"])
    writeFileSync(join(source, "Contents/MacOS", exe), "adhoc", { mode: 0o755 });
  writeFileSync(deliverable, "previous");
  for (const tool of ["mktemp", "dirname"]) symlinkSync(join("/usr/bin", tool), join(bin, tool));
  for (const tool of ["cp", "mv", "rm"]) symlinkSync(join("/bin", tool), join(bin, tool));
  for (const tool of ["uname", "ditto", "codesign", "xcrun", "plutil", "spctl"])
    writeFileSync(join(bin, tool), driver, { mode: 0o755 });
  function run(args = options, overrides = {}) {
    writeFileSync(log, "");
    const result = spawnSync("/bin/bash", [script, ...args], {
      cwd: root,
      encoding: "utf8",
      env: {
        HOME: root,
        PATH: bin,
        HSM_TERM_WORK: work,
        LOG: log,
        STATUS: "Accepted",
        PLATFORM: "Darwin",
        FAIL: "",
        ...overrides,
      },
    });
    assert.deepEqual(readdirSync(work).sort(), ["Blood Terminal.app", "Blood Terminal.zip"]);
    const calls = readFileSync(log, "utf8")
      .trim()
      .split("\n")
      .filter(Boolean)
      .map((line) => line.split("\t"));
    return { ...result, calls, zip: readFileSync(deliverable, "utf8").trim() };
  }
  return { run, source };
}

test("release signs nested helpers first, submits once and ships only the verified, stapled copy", (t) => {
  const { run, source } = fixture(t);
  const { status, stderr, calls, zip } = run();
  assert.equal(status, 0, stderr);
  const app = calls[1][2];
  assert.match(app, /\/\.release\.[^/]+\/Blood Terminal\.app$/);
  const stage = join(app, "..");
  const sign = [
    "codesign",
    "--force",
    "--sign",
    identity,
    "--options",
    "runtime",
    "--timestamp",
    "--identifier",
  ];
  const verify = ["codesign", "--verify", "--deep", "--strict", "--verbose=2", app];
  const archive = ["ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", app];
  assert.deepEqual(calls, [
    ["uname", "-s"],
    ["ditto", source, app],
    [...sign, "dev.hsm.keep", join(app, "Contents/MacOS/keep")],
    [...sign, "dev.hsm.look", join(app, "Contents/MacOS/look")],
    [...sign, "dev.hsm.blood-terminal", app],
    verify,
    [...archive, join(stage, "submission.zip")],
    [
      "xcrun",
      "notarytool",
      "submit",
      join(stage, "submission.zip"),
      "--keychain-profile",
      profile,
      "--wait",
      "--output-format",
      "plist",
    ],
    ["plutil", "-extract", "status", "raw", "-o", "-", join(stage, "result.plist")],
    ["xcrun", "stapler", "staple", app],
    ["xcrun", "stapler", "validate", app],
    verify,
    ["spctl", "--assess", "--type", "execute", "--verbose=2", app],
    [...archive, join(stage, "release.zip")],
  ]);
  assert.equal(zip, "stapled");
  assert.equal(readFileSync(join(source, "Contents/MacOS/keep"), "utf8"), "adhoc");
});

test("release requires an explicit Developer ID, keychain profile, macOS and both helpers", (t) => {
  const { run, source } = fixture(t);
  for (const args of [
    [],
    ["--identity", identity],
    ["--keychain-profile", profile],
    ["--identity", "-", "--keychain-profile", profile],
  ]) {
    const result = run(args);
    assert.equal(result.status, 2);
    assert.deepEqual(result.calls, []);
  }
  const linux = run(options, { PLATFORM: "Linux" });
  assert.equal(linux.status, 1);
  assert.match(linux.stderr, /macOS/);
  rmSync(join(source, "Contents/MacOS/look"));
  const missing = run();
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /Missing look/);
  assert.deepEqual(missing.calls, [["uname", "-s"]]);
});

test("a failed signature, rejected submission or failed verification leaves the previous ZIP intact", (t) => {
  const { run } = fixture(t);
  for (const [overrides, last] of [
    [{ FAIL: "sign" }, "codesign"],
    [{ STATUS: "Invalid" }, "plutil"],
    [{ FAIL: "validate" }, "xcrun"],
    [{ FAIL: "assess" }, "spctl"],
  ]) {
    const result = run(options, overrides);
    assert.notEqual(result.status, 0);
    assert.equal(result.calls.at(-1)[0], last);
    assert.equal(result.zip, "previous");
  }
});
