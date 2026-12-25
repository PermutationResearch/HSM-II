// Throwaway repositories and places for the tests of the built program.
import assert from "node:assert/strict";
import { execFileSync, spawnSync, spawn } from "node:child_process";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { connect } from "node:net";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";

export const BIN = process.env.CHECKOUT_BIN ?? resolve(import.meta.dirname, "checkout");

export const mountTable = () =>
  existsSync("/sbin/mount")
    ? execFileSync("/sbin/mount", { encoding: "utf8" })
    : readFileSync("/proc/self/mounts", "utf8").replace(/^(\S+) (\S+) /gm, "$1 on $2 (");

/** The programs running for a state folder, each as `PID what it was started with`. */
export const runningFor = (state) =>
  execFileSync("ps", ["-axww", "-o", "pid=,command="], { encoding: "utf8" })
    .split("\n")
    .filter((line) => line.includes(`--state ${state} `));

/**
 * Connects to a door and leaves at once, many times over. macOS then fails
 * `accept` itself, which must not end who is behind the door.
 */
export const slam = (target, times = 50) =>
  Promise.all(
    Array.from(
      { length: times },
      () =>
        new Promise((done) => {
          const socket = connect(target);
          socket.on("connect", () => socket.destroy());
          socket.on("error", () => {});
          socket.on("close", done);
        }),
    ),
  );

/** Stops the server of a lab and takes away what is still mounted in it. */
function unmountAll(root, env) {
  spawnSync(BIN, ["serve", "stop"], { env });
  for (const line of mountTable().split("\n")) {
    const at = line.split(" on ")[1]?.split(" (")[0];
    if (!at?.startsWith(root)) continue;
    if (spawnSync("fusermount3", ["-uz", at]).status !== 0) spawnSync("/sbin/umount", ["-f", at]);
  }
  assert.ok(!mountTable().includes(root), "still mounted: not removing the folders");
}

/** A repository with `files` committed, and places of its own for checkouts. */
export function lab(t, files = {}, git = true) {
  const root = realpathSync(mkdtempSync(join(homedir(), ".checkout-test-")));
  // What must happen before the folders go, such as unmounting.
  const cleanup = [];
  t.after(() => {
    for (const undo of cleanup.reverse()) undo();
    unmountAll(root, env);
    // What was left running in these folders was started by this test.
    spawnSync("pkill", ["-f", root]);
    rmSync(root, { recursive: true, force: true });
  });
  const src = join(root, "src");
  mkdirSync(src);
  // A home of its own: the settings of whoever runs the tests are not theirs.
  const home = join(root, "home");
  mkdirSync(home);
  const env = {
    ...process.env,
    HOME: home,
    CHECKOUTS_DIR: join(root, "work"),
    CHECKOUTS_STATE: join(root, "state"),
  };
  // Settings and state are below that home, also on a stand-in machine.
  delete env.XDG_CONFIG_HOME;
  delete env.XDG_STATE_HOME;
  const put = (base) => (path, text) => {
    mkdirSync(dirname(join(base, path)), { recursive: true });
    writeFileSync(join(base, path), text);
  };
  const l = {
    cleanup,
    root,
    home,
    src,
    env,
    work: join(root, "work", "c"),
    put: put(src),
    edit: put(join(root, "work", "c")),
    run: (...a) => spawnSync(BIN, a, { cwd: src, encoding: "utf8", env }),
    ok: (...a) => {
      const r = l.run(...a);
      assert.equal(r.status, 0, `${a.join(" ")}: ${r.stderr}`);
      return r.stdout.trimEnd();
    },
    git: (...a) =>
      execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...a], {
        cwd: src,
        encoding: "utf8",
      }).trimEnd(),
    has: (path) => readFileSync(join(src, path), "utf8"),
    /** Every file and its content, to show that nothing was touched. */
    state: () =>
      readdirSync(src, { recursive: true })
        .filter((p) => !p.startsWith(".git/") && p !== ".git")
        .sort()
        .map((p) => {
          const s = lstatSync(join(src, p));
          return [p, s.mode, s.isFile() ? readFileSync(join(src, p), "utf8") : ""];
        }),
  };
  for (const [path, text] of Object.entries(files)) l.put(path, text);
  if (git) {
    l.git("init", "-q");
    l.git("add", "-A");
    l.git("commit", "-qm", "start");
  }
  return l;
}

/**
 * A lab with an `ssh` on the PATH that runs the command here, in a home folder
 * per machine name, and notes what it was asked.
 */
export function remoteLab(t, files) {
  const l = lab(t, files);
  mkdirSync(join(l.root, "bin"));
  writeFileSync(
    join(l.root, "bin/ssh"),
    `#!/bin/sh
if [ "$1" = -F ]; then shift 2; fi
if [ "$1" = -N ]; then
  # A forwarded socket: here both ends are one disk, so a symlink does it.
  while [ "$1" != -R ]; do shift; done
  there=\${2%%:*} back=\${2#*:}
  ln -sfn "$back" "$there"
  trap 'rm -f "$there"; exit' TERM INT HUP
  while :; do sleep 0.2; done
fi
[ "$1" = -t ] && shift
[ "$1" = -- ] && shift
host=$1
shift
echo "$host $*" >>"${l.root}/ssh.log"
[ "$host" = down ] && { echo "ssh: cannot reach $host" >&2; exit 255; }
unset CHECKOUTS_DIR CHECKOUTS_STATE
mkdir -p "${l.root}/hosts/$host" && cd "${l.root}/hosts/$host" || exit 1
# Each line of \`drop\` says what becomes of one connection: it closes \`before\`
# the command starts, or \`after\` it ran, or (\`-\`) holds.
if [ -s "${l.root}/drop" ]; then
  when=$(head -n 1 "${l.root}/drop")
  sed 1d "${l.root}/drop" >"${l.root}/drop.left" && mv "${l.root}/drop.left" "${l.root}/drop"
fi
closed() { echo "Connection to $host closed by remote host." >&2; exit 255; }
[ "$when" = before ] && closed
[ "$when" = after ] && { HOME=$PWD sh -c "$*"; closed; }
HOME=$PWD exec sh -c "$*"
`,
    { mode: 0o755 },
  );
  /** How the next connections go: see the stand-in above. */
  l.drop = (...how) => writeFileSync(join(l.root, "drop"), how.map((h) => `${h}\n`).join(""));
  /** How many connections were made. */
  l.asked = () => readFileSync(join(l.root, "ssh.log"), "utf8").split("\n").length - 1;
  // The other machines have this build, not another `checkout` there may be.
  l.env.PATH = `${join(l.root, "bin")}:${dirname(BIN)}:${l.env.PATH}`;
  l.far = (host, path) => join(l.root, "hosts", host, path);
  // The servers those machines started.
  l.cleanup.push(() => {
    const hosts = join(l.root, "hosts");
    for (const host of existsSync(hosts) ? readdirSync(hosts) : []) {
      const env = { ...l.env, HOME: join(hosts, host) };
      delete env.CHECKOUTS_DIR;
      delete env.CHECKOUTS_STATE;
      spawnSync(BIN, ["serve", "stop"], { env });
    }
  });
  return l;
}

export const hasSmb = spawnSync("smbclient", ["--version"]).status === 0;

/** Starts `checkout smb` and gives a way to run smbclient against it. */
export async function smb(l, what) {
  const child = spawn(BIN, ["smb", what], { env: l.env, stdio: ["ignore", "pipe", "pipe"] });
  l.cleanup.push(() => child.kill());
  let out = "";
  let err = "";
  child.stderr.on("data", (d) => (err += d));
  await new Promise((done, failed) => {
    child.stdout.on("data", (d) => (out += d).includes("password") && done());
    child.on("exit", (code) => failed(new Error(`smb ended with ${code}: ${err}`)));
  });
  const said = Object.fromEntries(
    out
      .trim()
      .split("\n")
      .map((x) => x.split(" ")),
  );
  return (commands, password = said.password, flags = []) =>
    spawnSync(
      "smbclient",
      [
        `//127.0.0.1/${said.share}`,
        "-p",
        said.port,
        "-U",
        `${said.user}%${password}`,
        ...flags,
        "-c",
        commands,
      ],
      { cwd: l.root, encoding: "utf8", timeout: 30_000 },
    );
}
