// What the test files of the stand-in share.
import { execFileSync } from "node:child_process";

let failed = 0;

export async function step(name, work, most = 30_000) {
  let timer;
  try {
    const late = new Promise(
      (_, no) => (timer = setTimeout(() => no(new Error("too slow")), most)),
    );
    await Promise.race([work(), late]);
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(
      `FAIL ${name}: ${String(e?.stack ?? e)
        .replaceAll("\n", " | ")
        .slice(0, 900)}`,
    );
  } finally {
    clearTimeout(timer);
  }
}

export function done() {
  console.log(`${failed} failed`);
  process.exit(failed ? 1 : 0);
}

export const url = process.env.E2B_API_URL;
export const user = { "X-API-KEY": process.env.E2B_API_KEY };
export const admin = { "X-Admin-Token": process.env.ADMIN_KEY };

export const pause = (ms) => new Promise((go) => setTimeout(go, ms));

/** One request, and what came of it. */
export async function api(method, path, headers = user, body, signal) {
  const r = await fetch(url + path, {
    signal,
    method,
    headers,
    body: body === undefined || typeof body === "string" ? body : JSON.stringify(body),
  });
  const text = await r.text();
  let json = null;
  try {
    json = JSON.parse(text);
  } catch {}
  return { status: r.status, text, json, headers: r.headers };
}

/** The program itself, as the one who owns the server's home. */
export const cli = (...words) =>
  execFileSync(
    "sudo",
    [
      "env",
      `MICROVM_HOME=${process.env.MICROVM_HOME}`,
      `MICROVM_PASSWORD=${process.env.USER_PASSWORD}`,
      process.env.MICROVM_BIN,
      ...words,
    ],
    { encoding: "utf8" },
  ).trim();

/** What leads to a sandbox's envd, or one of its ports. */
export const to = (sandbox, port, headers = {}) => ({
  "E2b-Sandbox-Id": sandbox.sandboxId,
  "E2b-Sandbox-Port": String(port),
  ...headers,
});
