import assert from 'node:assert/strict';
import { createHmac, generateKeyPairSync, sign } from 'node:crypto';
import { test } from 'node:test';

import {
  deliverDiscord,
  deliverSlack,
  deliverTelegram,
  normalizeDiscordInteraction,
  normalizeDiscordMessage,
  normalizeSlackEvent,
  normalizeTelegramUpdate,
  verifyDiscordRequest,
  verifySlackRequest,
  verifyTelegramRequest,
} from './transport.mjs';

function response(body, status = 200) {
  return new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
}

test('Slack signatures reject replayed timestamps and accept the canonical signing base', () => {
  const rawBody = JSON.stringify({ type: 'event_callback' });
  const timestamp = '1700000000';
  const signingSecret = 'fixture-signing-secret';
  const signature = `v0=${createHmac('sha256', signingSecret).update(`v0:${timestamp}:${rawBody}`).digest('hex')}`;
  assert.equal(verifySlackRequest({ rawBody, timestamp, signature, signingSecret, now: 1700000000_000 }), true);
  assert.equal(verifySlackRequest({ rawBody, timestamp, signature, signingSecret, now: 1700001000_000 }), false);
  assert.equal(verifySlackRequest({ rawBody, timestamp, signature: `${signature}0`, signingSecret, now: 1700000000_000 }), false);
});

test('Telegram verification uses the configured webhook secret', () => {
  assert.equal(verifyTelegramRequest({ suppliedSecret: 'correct', webhookSecret: 'correct' }), true);
  assert.equal(verifyTelegramRequest({ suppliedSecret: 'wrong', webhookSecret: 'correct' }), false);
  assert.equal(verifyTelegramRequest({ suppliedSecret: '', webhookSecret: '' }), false);
});

test('Discord verifies Ed25519 signatures over timestamp plus raw body', () => {
  const { publicKey, privateKey } = generateKeyPairSync('ed25519');
  const rawPublicKey = publicKey.export({ format: 'der', type: 'spki' }).subarray(-32).toString('hex');
  const rawBody = JSON.stringify({ type: 1 });
  const timestamp = '1700000000';
  const signature = sign(null, Buffer.from(`${timestamp}${rawBody}`), privateKey).toString('hex');
  assert.equal(verifyDiscordRequest({ rawBody, timestamp, signature, publicKey: rawPublicKey }), true);
  assert.equal(verifyDiscordRequest({ rawBody: `${rawBody} `, timestamp, signature, publicKey: rawPublicKey }), false);
});

test('Telegram updates retain topics and media evidence', () => {
  const message = normalizeTelegramUpdate({
    update_id: 99,
    message: {
      message_id: 7,
      message_thread_id: 4,
      chat: { id: -1001, type: 'supergroup' },
      from: { id: 42 },
      caption: 'look',
      photo: [{ file_id: 'small' }, { file_id: 'large' }],
    },
  }, 'bot-one');
  assert.equal(message.externalWorkspaceId, 'bot-one');
  assert.equal(message.externalThreadId, '-1001:4');
  assert.deepEqual(message.artifactRefs, ['telegram:file:large']);
});

test('Slack events retain channel and thread identity while dropping bot loops', () => {
  const message = normalizeSlackEvent({
    type: 'event_callback', team_id: 'T1', event_id: 'Ev1',
    event: { type: 'message', channel: 'C1', user: 'U1', ts: '1.2', thread_ts: '1.1', text: 'hello' },
  });
  assert.equal(message.externalThreadId, 'C1:1.1');
  assert.equal(message.externalMessageId, 'Ev1');
  assert.equal(normalizeSlackEvent({
    type: 'event_callback', team_id: 'T1', event_id: 'Ev2',
    event: { type: 'message', channel: 'C1', bot_id: 'B1', ts: '2.0', text: 'loop' },
  }), null);
});

test('Discord command interactions normalize to a governed inbound message', () => {
  const message = normalizeDiscordInteraction({
    id: 'I1', application_id: 'A1', guild_id: 'G1', channel_id: 'C1', type: 2,
    member: { user: { id: 'U1' } },
    token: 'must-not-survive',
    data: { name: 'ask', options: [{ name: 'prompt', value: 'status' }] },
  });
  assert.equal(message.text, '/ask prompt=status');
  assert.equal(message.externalWorkspaceId, 'G1');
  assert.match(message.metadata.token_hash, /^sha256:[0-9a-f]{64}$/);
  assert.doesNotMatch(JSON.stringify(message), /must-not-survive/);
});

test('Discord gateway messages retain attachments and reject bot loops', () => {
  const message = normalizeDiscordMessage({
    id: 'M1', guild_id: 'G1', channel_id: 'C1', content: '',
    author: { id: 'U1', username: 'operator' },
    attachments: [{ id: 'A1', filename: 'report.pdf', content_type: 'application/pdf', size: 42 }],
  });
  assert.equal(message.text, '[Discord media message]');
  assert.equal(message.externalWorkspaceId, 'G1');
  assert.deepEqual(message.artifactRefs, ['discord:attachment:A1']);
  assert.equal(normalizeDiscordMessage({
    id: 'M2', channel_id: 'C1', content: 'loop', author: { id: 'B1', bot: true },
  }), null);
});

test('real delivery adapters address each platform API and return external ids', async () => {
  const calls = [];
  const fetchImpl = async (url, init) => {
    calls.push({ url: String(url), init, body: JSON.parse(init.body) });
    if (String(url).includes('telegram')) return response({ ok: true, result: { message_id: 10 } });
    if (String(url).includes('slack')) return response({ ok: true, ts: '3.4' });
    return response({ id: 'discord-message' });
  };
  const telegram = await deliverTelegram({ botToken: 'telegram-token' }, { external_thread_id: '-1:8', body: 'hi' }, fetchImpl);
  const slack = await deliverSlack({ botToken: 'slack-token' }, { external_thread_id: 'C1:1.1', body: 'hi' }, fetchImpl);
  const discord = await deliverDiscord({ botToken: 'discord-token' }, { external_thread_id: 'C2', body: 'hi' }, fetchImpl);
  assert.equal(telegram.externalMessageId, '10');
  assert.equal(slack.externalMessageId, '3.4');
  assert.equal(discord.externalMessageId, 'discord-message');
  assert.equal(calls[0].body.message_thread_id, 8);
  assert.equal(calls[1].body.thread_ts, '1.1');
  assert.equal(calls[2].init.headers.authorization, 'Bot discord-token');
});

test('platform errors do not expose bot credentials', async () => {
  await assert.rejects(
    () => deliverTelegram({ botToken: 'super-secret-token' }, { external_thread_id: '1', body: 'hi' }, async () => response({ ok: false, description: 'denied' }, 401)),
    (error) => !error.message.includes('super-secret-token'),
  );
});

test('an upstream server failure cannot authorize repeating a possibly delivered message', async () => {
  await assert.rejects(deliverTelegram({ botToken: 'fixture' }, { external_thread_id: '10', body: 'fixture' }, async () => new Response('{}', { status: 503 })), (error) => {
    assert.equal(error.retryable, false, 'a server error is an ambiguous external effect');
    assert.equal(error.deliveryUnknown, true);
    return true;
  });
});

test('malformed or incomplete success responses never fabricate delivery receipts', async () => {
  const item = { external_thread_id: 'fixture', body: 'fixture' };
  for (const deliver of [deliverTelegram, deliverSlack, deliverDiscord]) {
    for (const payload of ['not-json', '{}', 'null', '{"ok":true}']) {
      await assert.rejects(deliver({ botToken: 'fixture' }, item, async () => new Response(payload, { status: 200 })), (error) => {
        assert.equal(error.retryable, false);
        assert.equal(error.deliveryUnknown, true);
        return true;
      });
    }
  }
});
