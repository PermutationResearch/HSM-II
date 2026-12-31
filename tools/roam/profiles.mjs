import { mkdir, open, unlink } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join } from "node:path";

export function location(id, home) {
  if (!/^[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,79}$/.test(id ?? "")) throw Error("Invalid profile");
  return join(home, ".config", "blood-roam", id + ".json");
}

function endpoint(origin) {
  const url = new URL(origin);
  const local = ["127.0.0.1", "[::1]", "localhost"].includes(url.hostname);
  if (
    url.origin !== origin ||
    !(url.protocol === "https:" || (local && url.protocol === "http:"))
  ) {
    throw Error("Invalid origin");
  }
  return url;
}

function checkTarget(session, conversation) {
  if (
    typeof session !== "string" ||
    !session.trim() ||
    typeof conversation !== "string" ||
    !/^[1-9][0-9]{0,19}$/.test(conversation)
  )
    throw Error("Invalid session or conversation");
}

export async function profile(id, home = homedir()) {
  const file = await open(location(id, home), "r");
  try {
    const stat = await file.stat();
    if (!stat.isFile() || stat.uid !== process.getuid() || stat.mode & 0o077)
      throw Error("Private file required");
    const { origin, token, session, conversation } = JSON.parse(await file.readFile("utf8"));
    checkTarget(session, conversation);
    const url = endpoint(origin);
    if (typeof token !== "string" || !/^\S+$/.test(token)) throw Error("Invalid token");
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    url.pathname = "/chord";
    return { url, token, session, conversation };
  } finally {
    await file.close();
  }
}

// Use the official device sign-in flow. Reserve a new file before spending
// the one-time link. A profile can never silently replace another identity.
export async function pair(id, session, conversation, link, home = homedir()) {
  const path = location(id, home);
  checkTarget(session, conversation);
  const url = new URL(link);
  const origin = endpoint(url.origin).origin;
  if (
    url.username ||
    url.password ||
    url.search ||
    url.pathname !== "/_pi-roam/sign-in/link/" ||
    !url.hash
  ) {
    throw Error("Expected a device link");
  }
  const secret = url.hash.slice(1);
  url.hash = "";
  await mkdir(dirname(path), { recursive: true, mode: 0o700 });
  const file = await open(path, "wx", 0o600);
  try {
    const answer = await fetch(url, {
      method: "POST",
      redirect: "error",
      signal: AbortSignal.timeout(10000),
      headers: { "content-type": "application/json", "user-agent": "Blood Terminal Roam", origin },
      body: JSON.stringify({ token: secret }),
    });
    if (!answer.ok) throw Error("Sign-in refused");
    const { token } = await answer.json();
    if (typeof token !== "string" || !/^\S+$/.test(token)) throw Error("No device sign-in");
    await file.writeFile(JSON.stringify({ origin, session, conversation, token }) + "\n");
  } catch (error) {
    await unlink(path);
    throw error;
  } finally {
    await file.close();
  }
}
