// What the tests of machines and of the server share: a home of its own for
// each, a folder with the probe, and the built program.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { chmodSync, cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { after } from "node:test";

const here = import.meta.dirname;
export const BIN = process.env.MICROVM_BIN ?? resolve(here, "microvm");
export const KERNEL = process.env.MICROVM_KERNEL ?? join(homedir(), ".local/share/microvm/kernel");
const kit = mkdtempSync(join(tmpdir(), "microvm-kit-"));
after(() => rmSync(kit, { recursive: true, force: true }));
execFileSync(join(here, "build-native.sh"), [join(here, "native/probe.c"), join(kit, "probe")]);

export function box(t) {
  // Short, as the path of a socket may have 104 characters.
  const top = mkdtempSync(join(process.env.MICROVM_TEST_DIR ?? "/tmp", "mv-"));
  const home = join(top, "home");
  const env = { ...process.env, MICROVM_HOME: home, MICROVM_KERNEL: KERNEL };
  const folder = (name) => {
    const dir = join(top, name);
    mkdirSync(dir);
    cpSync(join(kit, "probe"), join(dir, "probe"));
    chmodSync(join(dir, "probe"), 0o755);
    writeFileSync(join(dir, "note"), `${name}\n`);
    return dir;
  };
  const vm = (...args) => {
    const r = spawnSync(BIN, args, { env, maxBuffer: 1e8, timeout: 300_000 });
    return { code: r.status, out: r.stdout.toString(), err: r.stderr.toString() };
  };
  const ok = (...args) => {
    const r = vm(...args);
    assert.equal(r.code, 0, `${args.join(" ")}: ${r.err}`);
    return r.out;
  };
  const probe = (name, ...words) => ok("exec", name, "--", "/work/probe", ...words);
  const list = (...args) => JSON.parse(ok("list", "--json", ...args));
  const clean = [];
  t.after(async () => {
    for (const end of clean) await end();
    for (const m of list()) if (m.state !== "snapshot") vm("stop", m.name);
    rmSync(top, { recursive: true, force: true });
  });
  return { top, home, env, folder, vm, ok, probe, list, clean };
}

/** Waits until `what` returns something true. */
export async function until(what, ms = 30_000) {
  const end = Date.now() + ms;
  for (;;) {
    const got = await what();
    if (got) return got;
    assert.ok(Date.now() < end, `nothing came of ${what}`);
    await new Promise((done) => setTimeout(done, 100));
  }
}

/** An image with the probe and nothing else. */
export function image(b, name) {
  const context = b.folder(`ctx-${name}`);
  writeFileSync(join(context, "Dockerfile"), "FROM scratch\nCOPY probe /probe\nCOPY note /note\n");
  b.ok("build", context, "--as", name);
}

/** Starts the server of a home on a free port, and asks it things with its key. */
export async function server(b, flags = ["--port", "0"]) {
  const child = spawn(BIN, ["serve", ...flags], { env: b.env });
  let out = "",
    err = "";
  child.stdout.on("data", (d) => (out += d));
  child.stderr.on("data", (d) => (err += d));
  b.clean.push(() => child.kill("SIGKILL"));
  await until(() => out.includes("\n") || child.exitCode !== null);
  const base = out.split("\n")[0];
  assert.match(base, /^http:\/\/127\.0\.0\.1:\d+$/, err);
  const key = b.ok("key").trim();
  const admin = { "X-Admin-Token": b.ok("key", "--admin").trim() };
  const ask = async (method, path, body, headers = {}) => {
    const raw = typeof body === "string" || body instanceof Uint8Array;
    const r = await fetch(base + path, {
      method,
      headers: { "X-API-KEY": key, ...headers },
      body: body === undefined || raw ? body : JSON.stringify(body),
    });
    const text = await r.text();
    let json;
    try {
      json = JSON.parse(text);
    } catch {}
    return { status: r.status, text, json, headers: r.headers };
  };
  /** As `ask`, and it has to answer with this status. */
  const want = async (status, method, path, body, headers) => {
    const r = await ask(method, path, body, headers);
    assert.equal(r.status, status, `${method} ${path}: ${r.status} ${r.text}`);
    return r.json;
  };
  return { base, key, admin, port: Number(base.split(":")[2]), ask, want, log: () => err };
}
