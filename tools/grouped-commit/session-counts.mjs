#!/usr/bin/env node
// Feed changes from "blood-agent sessions daemon" to the local Blood server.
// No identifiers, paths or transcript data leave the owner process pipeline.
import { createInterface } from "node:readline";
import { stdin, stdout, argv } from "node:process";

const port = Number(argv[2]);
if (!Number.isInteger(port) || port < 1 || port > 65535 || argv.length !== 3) {
  throw new Error("Usage: blood-agent sessions daemon | node session-counts.mjs PORT");
}
const endpoint = "http://127.0.0.1:" + port + "/v1/values/session-counts";
let previous;
for await (const line of createInterface({ input: stdin })) {
  const { sessions, units } = JSON.parse(line);
  if (!Array.isArray(sessions) || !Array.isArray(units)) throw new Error("Invalid owner board");
  const value = JSON.stringify({ sessions: sessions.length, units: units.length });
  if (value === previous) continue;
  const response = await fetch(endpoint, {
    method: "PUT",
    redirect: "error",
    signal: AbortSignal.timeout(5000),
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ value }),
  });
  if (response.status !== 200) throw new Error("Session update failed: HTTP " + response.status);
  const receipt = await response.json();
  if (receipt.id !== "session-counts" || receipt.value !== value)
    throw new Error("Invalid commit receipt");
  previous = value;
  stdout.write(value + "\n");
}
