// `agent bash` where only an old bash is on PATH. It fetches bash's source from
// ftp.gnu.org and builds it, so it runs only when AGENT_TEST_BUILD_BASH is set.

import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

import { BIN } from "./chat-bench.mjs";

// Every program of the system but its shell, so only the old one is found.
function place(t) {
  const root = mkdtempSync(join(homedir(), ".agent-bash-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const bin = join(root, "bin");
  mkdirSync(bin);
  for (const name of readdirSync("/usr/bin"))
    if (name !== "bash") symlinkSync(join("/usr/bin", name), join(bin, name));
  writeFileSync(
    join(bin, "bash"),
    `#!/bin/sh\ncase "$*" in *BASH_VERSINFO*) echo 3; exit;; esac\nexec /usr/bin/bash "$@"\n`,
  );
  chmodSync(join(bin, "bash"), 0o755);
  return {
    PATH: bin,
    HOME: root,
    AGENT_STATE: join(root, "state"),
    AGENT_CONFIG: join(root, "config"),
  };
}

const PTY = `
import os, pty, sys, time, select
pid, fd = pty.fork()
if pid == 0:
    os.execv(sys.argv[1], sys.argv[1:])
out, said = b"", False
end = time.time() + 230
while time.time() < end:
    if select.select([fd], [], [], 0.2)[0]:
        try: d = os.read(fd, 4096)
        except OSError: break
        if not d: break
        out += d
    if not said and b"[y/N]" in out:
        os.write(fd, os.environ["ANSWER"].encode() + b"\\r"); said = True
sys.stdout.write(out.decode(errors="replace"))
sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))
`;

async function run(env, answer) {
  const child = spawn("python3", ["-c", PTY, BIN, "bash", "-c", "echo version=$BASH_VERSION"], {
    env: { ...env, ANSWER: answer },
  });
  let out = "";
  child.stdout.on("data", (d) => (out += d));
  await once(child, "close");
  return out;
}

test("an old bash is said, and a yes builds a new one that is then used", async (t) => {
  if (!process.env.AGENT_TEST_BUILD_BASH) return t.skip("set AGENT_TEST_BUILD_BASH=1");
  const env = place(t);
  const no = await run(env, "n");
  assert.match(no, /brew install bash/);
  assert.doesNotMatch(no, /built/);
  const quiet = execFileSync(BIN, ["bash", "-c", "echo hi"], { env, encoding: "utf8" });
  assert.equal(quiet, "hi\n");
  const yes = await run(env, "y");
  assert.match(yes, /checksum matches/);
  assert.match(yes, /version=5\.3/, yes);
  const after = execFileSync(BIN, ["bash", "-c", "echo $BASH_VERSINFO"], { env, encoding: "utf8" });
  assert.equal(after, "5\n");
});
