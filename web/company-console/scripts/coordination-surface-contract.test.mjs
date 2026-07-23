import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("durable coordination Console uses only receipt-backed channel controls", () => {
  const page = read("app/workspace/coordination/page.tsx");
  const channel = read("../../src/company_os/agent_channel.rs");

  assert.match(page, /data-testid="coordination-surface"/);
  assert.match(page, /data-testid="coordination-message-stream"/);
  assert.match(page, /data-testid="coordination-moderation-ledger"/);
  assert.match(page, /agent-channel-messages.*\/ack/);
  assert.match(page, /\/presence/);
  assert.match(page, /payload\.presence/, "live roster must consume timestamped presence details");
  assert.match(page, /Live roster · advisory presence/);
  assert.match(page, /since heartbeat/);
  assert.match(page, /expires in/);
  assert.match(page, /stale/);
  assert.match(page, /agent-channel-messages.*\/moderation/);
  assert.match(page, /maxLength=\{512\}/, "moderation reasons stay bounded client-side");
  assert.match(page, /crypto\.randomUUID\(\)/, "durable sends carry an idempotency key");
  assert.match(page, /Presence never grants work, mutation, or scheduling authority/);
  assert.match(page, /Beads remains task authority; dialogue remains conversation authority/);
  assert.doesNotMatch(page, /localStorage|sessionStorage|CHANNEL_STORAGE_KEY/, "no legacy browser-local channel authority");

  assert.match(channel, /auth_mode.*principal_token/s, "moderation requires authenticated principal token");
  assert.match(channel, /list_active_moderation_tx/, "restoration has an operator-only durable ledger");
  assert.match(channel, /never original text/, "moderation ledger cannot re-expose hidden message bodies");
});
