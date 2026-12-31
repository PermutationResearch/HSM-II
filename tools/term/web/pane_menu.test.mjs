import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";

for (const fixture of ["pane_menu_test", "limits_menu_test"]) {
  test(fixture, { skip: process.platform !== "darwin", timeout: 30000 }, (t) => {
    const dir = mkdtempSync(path.join(tmpdir(), "bterm-menu-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const bin = path.join(dir, fixture);
    execFileSync("clang", [
      "-std=c17",
      "-fobjc-arc",
      "-fblocks",
      "-Wall",
      "-Wextra",
      "-Werror",
      "-Wno-unused-parameter",
      "-framework",
      "AppKit",
      "-framework",
      "CoreGraphics",
      "-framework",
      "CoreText",
      "-framework",
      "QuartzCore",
      path.join(import.meta.dirname, fixture + ".m"),
      "-o",
      bin,
    ]);
    execFileSync(bin, [], { timeout: 10000 });
  });
}
