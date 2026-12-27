// Optional host-side APNs sender. The pairing key stays with keep serve.
// Only session names, opaque prompt identifiers and coarse status leave this host.
import { connect } from "node:http2";
import { sign } from "node:crypto";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";

export function notifications(previous, sessions, now, settings = {}, lastBusy = now) {
  const {
    attention = true,
    finished = false,
    live: showLive = true,
    delay = 30,
    away = 60,
    linger = 180,
  } = settings;
  const near = sessions.some(
    (s) => s.attached && s.desktop_idle_ms >= 0 && s.desktop_idle_ms < away * 1000,
  );
  const current = new Map();
  const messages = [];
  let blocked = 0;
  for (const { name, state, prompt = "", attached, desktop_idle_ms = -1 } of sessions) {
    const version = state + ":" + prompt;
    const prior = previous.get(name);
    const status = prior?.version === version ? { ...prior } : { version, since: now, sent: false };
    current.set(name, status);
    if (state === "blocked") blocked++;
    if (state === "working" || state === "blocked") lastBusy = now;
    if (status.sent) continue;
    if (state === "blocked") {
      // Waits are reconsidered when the person steps away. A terminal with
      // no measured local input gets the shorter focus grace period.
      if (!attention || near || (attached && desktop_idle_ms < 0 && now - status.since < delay))
        continue;
    } else {
      status.sent = true;
      if (!finished || near || !prior || !["done", "error"].includes(state)) continue;
    }
    status.sent = true;
    const aps = {
      alert: { title: "Blood Terminal", body: name + " · " + state },
      sound: "default",
    };
    if (state === "blocked" && prompt) aps.category = "KEEP_PROMPT";
    messages.push({ aps, name, prompt });
  }
  const waiting = attention && sessions.find((s) => s.state === "blocked" && s.prompt);
  const summary = { total: sessions.length, blocked };
  if (waiting) Object.assign(summary, { name: waiting.name, prompt: waiting.prompt });
  const end =
    !showLive || (!attention && !finished) || (lastBusy !== now && now - lastBusy >= linger);
  const live = {
    aps: {
      timestamp: now,
      event: end ? "end" : "update",
      "content-state": summary,
      ...(end ? { "dismissal-date": now } : { "stale-date": now + 120 }),
    },
  };
  const busy = sessions.some((s) => s.state === "working" || s.state === "blocked");
  const canStart =
    busy &&
    !near &&
    !end &&
    sessions.some(
      (s) =>
        (s.state === "working" || s.state === "blocked") &&
        (!s.attached || s.desktop_idle_ms >= 0 || now - current.get(s.name).since >= delay),
    );
  return { current, messages, live, lastBusy, busy, canStart };
}

// A push-to-start token is independent of the token for an existing activity.
// Start once per stretch of work. The phone supplies the update token after launch.
export function activityStart(snapshot, alreadyStarted) {
  if (!snapshot.canStart || alreadyStarted) return null;
  const state = snapshot.live.aps["content-state"];
  return {
    aps: {
      ...snapshot.live.aps,
      event: "start",
      "attributes-type": "KeepActivity",
      attributes: {},
      "input-push-token": 1,
      alert: {
        title: "Blood Terminal",
        body: state.blocked ? "A session needs attention" : "Session in progress",
      },
    },
  };
}

function providerToken(config, now) {
  const encode = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const header = encode({ alg: "ES256", kid: config.APNS_KEY_ID });
  const claims = encode({ iss: config.APNS_TEAM_ID, iat: now });
  const bytes = header + "." + claims;
  const signature = sign("sha256", Buffer.from(bytes), {
    key: readFileSync(config.APNS_KEY_FILE),
    dsaEncoding: "ieee-p1363",
  });
  return bytes + "." + signature.toString("base64url");
}

export async function deliver(device, payload, config, token, open = connect) {
  if (!/^[0-9a-f]{2,512}$/i.test(device.token)) throw new Error("Invalid APNs device");
  const live = device.platform === "ios-live" || device.platform === "ios-start";
  const bundle = config.APNS_BUNDLE_ID || "ca.hsm.bterm.ios";
  const client = open(
    config.APNS_PRODUCTION === "1"
      ? "https://api.push.apple.com"
      : "https://api.sandbox.push.apple.com",
  );
  try {
    await new Promise((resolve, reject) => {
      client.once("error", reject);
      client.setTimeout(10000, () => reject(new Error("APNs timeout")));
      const request = client.request({
        ":method": "POST",
        ":path": "/3/device/" + device.token,
        authorization: "bearer " + token,
        "apns-push-type": live ? "liveactivity" : "alert",
        "apns-priority": live && payload.aps.event !== "start" ? "5" : "10",
        "apns-topic": live ? bundle + ".push-type.liveactivity" : bundle,
        "apns-expiration": "0",
      });
      request.once("error", reject);
      request.once("response", (headers) => {
        if (headers[":status"] === 200) resolve();
        else reject(new Error("APNs returned " + headers[":status"]));
      });
      request.end(JSON.stringify({ ...payload, installation: device.id }));
    });
  } finally {
    client.destroy();
  }
}

async function run(config) {
  const home =
    config.HSM_KEEP_DIR || join(config.XDG_STATE_HOME || join(config.HOME, ".local/state"), "keep");
  for (const name of ["APNS_KEY_ID", "APNS_TEAM_ID", "APNS_KEY_FILE"]) {
    if (!config[name]) throw new Error("Missing " + name);
  }
  let token,
    issued = 0;
  let devices = new Map();
  while (true) {
    const now = Math.floor(Date.now() / 1000);
    if (now - issued > 2400) {
      token = providerToken(config, now);
      issued = now;
    }
    let registered = [];
    try {
      registered = JSON.parse(readFileSync(join(home, "mobile.json"), "utf8"));
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
    }
    const sessions = JSON.parse(
      execFileSync(config.KEEP_BIN || "keep", ["list", "--json"], { timeout: 10000 }),
    );
    const next = new Map();
    for (const device of registered) {
      if (!["ios", "ios-live", "ios-start"].includes(device.platform)) continue;
      if (
        device.transport &&
        (!/^[0-9a-f]{16}$/.test(device.transport) ||
          !existsSync(join(home, "device-" + device.transport + ".key")))
      )
        continue;
      const before = devices.get(device.token) || { sessions: new Map(), at: 0 };
      const snapshot = notifications(
        before.sessions,
        sessions,
        now,
        device.settings,
        before.lastBusy,
      );
      const { current, messages, live, lastBusy, busy } = snapshot;
      const summary = JSON.stringify(live.aps["content-state"]);
      try {
        if (device.platform === "ios-start") {
          const owner = device.id.replace(/-start$/, "");
          const active = registered.some(
            (other) =>
              other.platform === "ios-live" &&
              other.id === owner + "-live" &&
              !devices.get(other.token)?.ended,
          );
          const start = activityStart(snapshot, before.started || active);
          if (start) await deliver(device, start, config, token);
          next.set(device.token, {
            sessions: current,
            lastBusy,
            started: busy && Boolean(start || active || before.started),
          });
          continue;
        }
        if (device.platform === "ios-live") {
          if (
            before.ended ||
            (live.aps.event !== "end" && summary === before.summary && now - before.at < 60)
          ) {
            next.set(device.token, { ...before, lastBusy });
            continue;
          }
          await deliver(device, live, config, token);
        } else {
          for (const message of messages) await deliver(device, message, config, token);
        }
        next.set(device.token, {
          sessions: current,
          summary,
          at: now,
          lastBusy,
          ended: live.aps.event === "end",
        });
      } catch (error) {
        console.error("Delivery failed:", error.message);
        next.set(device.token, before);
      }
    }
    devices = next;
    await sleep(4000);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await run(process.env);
}
