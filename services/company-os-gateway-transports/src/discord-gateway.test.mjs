import assert from 'node:assert/strict';
import { test } from 'node:test';

import { DISCORD_GATEWAY_INTENTS, createDiscordGatewayWorker } from './discord-gateway.mjs';

class FakeWebSocket {
  static instances = [];

  constructor(url) {
    this.url = url;
    this.readyState = 1;
    this.sent = [];
    FakeWebSocket.instances.push(this);
  }

  addEventListener() {}

  send(value) {
    this.sent.push(JSON.parse(value));
  }

  close(code, reason) {
    this.readyState = 3;
    this.closed = { code, reason };
  }
}

test('Discord gateway identifies, ingests normal messages, heartbeats, and resumes', async () => {
  FakeWebSocket.instances.length = 0;
  const ingested = [];
  const intervals = [];
  const worker = createDiscordGatewayWorker({
    binding: {
      companyId: 'company-1',
      platform: 'discord',
      botToken: 'fixture-bot-token',
      discordGatewayUrl: 'wss://gateway.discord.test',
    },
    ingest: async (_binding, message) => ingested.push(message),
    WebSocketImpl: FakeWebSocket,
    setIntervalImpl: (callback, interval) => {
      intervals.push({ callback, interval });
      return intervals.length;
    },
    clearIntervalImpl: () => {},
    logger: { error: () => {} },
  });

  await worker.start();
  const socket = FakeWebSocket.instances[0];
  assert.equal(socket.url, 'wss://gateway.discord.test/?v=10&encoding=json');

  await worker.handlePayload({ op: 10, d: { heartbeat_interval: 45_000 } });
  assert.deepEqual(socket.sent[0], {
    op: 2,
    d: {
      token: 'fixture-bot-token',
      intents: DISCORD_GATEWAY_INTENTS,
      properties: { os: process.platform, browser: 'hsm-company-os', device: 'hsm-company-os' },
    },
  });

  await worker.handlePayload({
    op: 0,
    s: 7,
    t: 'READY',
    d: { session_id: 'session-1', resume_gateway_url: 'wss://resume.discord.test' },
  });
  await worker.handlePayload({
    op: 0,
    s: 8,
    t: 'MESSAGE_CREATE',
    d: { id: 'message-1', guild_id: 'guild-1', channel_id: 'channel-1', author: { id: 'user-1' }, content: 'status' },
  });
  assert.equal(ingested.length, 1);
  assert.equal(ingested[0].externalMessageId, 'message-1');

  await worker.handlePayload({ op: 10, d: { heartbeat_interval: 45_000 } });
  assert.deepEqual(socket.sent.at(-1), {
    op: 6,
    d: { token: 'fixture-bot-token', session_id: 'session-1', seq: 8 },
  });
  intervals.at(-1).callback();
  assert.deepEqual(socket.sent.at(-1), { op: 1, d: 8 });
  await worker.handlePayload({ op: 11 });
  assert.equal(worker.state().sessionId, 'session-1');

  worker.stop();
  assert.equal(socket.closed.code, 1000);
});

test('Discord invalid non-resumable sessions clear resume state', async () => {
  FakeWebSocket.instances.length = 0;
  const worker = createDiscordGatewayWorker({
    binding: { platform: 'discord', botToken: 'token', discordGatewayUrl: 'wss://gateway.discord.test' },
    ingest: async () => {},
    WebSocketImpl: FakeWebSocket,
    setTimeoutImpl: () => 1,
    clearTimeoutImpl: () => {},
    logger: { error: () => {} },
  });
  await worker.start();
  await worker.handlePayload({ op: 0, s: 9, t: 'READY', d: { session_id: 'session-2', resume_gateway_url: 'wss://resume.discord.test' } });
  await worker.handlePayload({ op: 9, d: false });
  assert.equal(worker.state().sessionId, null);
  assert.equal(worker.state().sequence, null);
  assert.equal(FakeWebSocket.instances[0].closed.code, 4000);
  worker.stop();
});
