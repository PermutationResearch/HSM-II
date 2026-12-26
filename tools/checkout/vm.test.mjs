// A checkout as the folder of a virtual machine. Needs a Mac and a built
// tools/microvm: MICROVM_BIN=… MICROVM_KERNEL=… node --test vm.test.mjs
import assert from "node:assert/strict";
import { cpSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { lab, mountTable } from "./lab.mjs";

const skip = process.platform !== "darwin" || !process.env.MICROVM_BIN;
const { box } = skip ? {} : await import("../microvm/box.mjs");

for (const copied of [true, false]) {
  test(`a machine works in a ${copied ? "copied" : "mounted"} checkout`, { skip }, (t) => {
    const b = box(t);
    const l = lab(t, { note: "from the Mac\n", "sub/two.txt": "two\n" });
    cpSync(join(b.folder("kit"), "probe"), join(l.src, "probe"));
    l.git("add", "-A");
    l.git("commit", "-qm", "probe");
    l.ok("new", ".", "--name", "c", ...(copied ? ["--copy"] : []));
    assert.equal(mountTable().includes(l.work), !copied);
    b.ok("start", "m", "--dir", l.work, "--rw");
    assert.equal(b.probe("m", "read", "/work/note"), "from the Mac\n");
    assert.equal(b.probe("m", "read", "/work/sub/two.txt"), "two\n");
    b.probe("m", "write", "/work/made-inside");
    b.probe("m", "write", "/work/sub/two.txt");
    writeFileSync(join(l.work, "later"), "later\n");
    assert.equal(b.probe("m", "read", "/work/later"), "later\n");
    assert.match(readFileSync(join(l.work, "made-inside"), "utf8"), /from the guest/);
    assert.match(l.ok("diff", "c"), /A\tlater\nA\tmade-inside\nM\tsub\/two\.txt/);
    assert.ok(!existsSync(join(l.src, "made-inside")));
    assert.equal(l.has("sub/two.txt"), "two\n");
    b.ok("stop", "m");
    l.ok("apply", "c");
    assert.match(l.has("made-inside"), /from the guest/);
    assert.match(l.has("sub/two.txt"), /from the guest/);
  });
}
