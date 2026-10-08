import assert from 'node:assert/strict';
import { createHmac, generateKeyPairSync, sign } from 'node:crypto';
import { chmod, mkdtemp, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Readable } from 'node:stream';
import { test } from 'node:test';

import { handleWebhook, loadConfig, processOutboxOnce } from './index.mjs';

function json(body, status = 200) {
  return new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
}

async function invokeWebhook(config, companyFetch, { path, body, headers = {} }) {
  const request = Readable.from([Buffer.from(body)]);
  request.method = 'POST';
  request.url = path;
  request.headers = Object.fromEntries(Object.entries(headers).map(([name, value]) => [name.toLowerCase(), value]));
  const result = { status: null, headers: null, body: null };
  const response = {
    headersSent: false,
    writeHead(status, responseHeaders) {
      result.status = status;
      result.headers = responseHeaders;
      this.headersSent = true;
    },
    end(encoded) { result.body = encoded; },
  };
  await handleWebhook(config, request, response, companyFetch, 1700000000_000);
  return { ...result, json: () => JSON.parse(result.body) };
}

test('configuration only loads secrets from a private bindings file', async () => {
  const root = await mkdtemp(join(tmpdir(), 'hsm-gateway-bindings-'));
  const path = join(root, 'bindings.json');
  await writeFile(path, JSON.stringify([{
    companyId: '00000000-0000-0000-0000-000000000001',
    platform: 'telegram', botToken: 'bot', webhookSecret: 'webhook',
  }]));
  await chmod(path, 0o600);
  const config = await loadConfig({
    HSM_GATEWAY_BINDINGS_FILE: path,
    HSM_COMPANY_API_BEARER_TOKEN: 'transport',
    HSM_PRINCIPAL_TOKEN: 'principal',
  });
  assert.equal(config.bindings[0].platform, 'telegram');
  assert.equal(config.port, 3851);
});

test('outbox processing claims, sends, and completes with a receipt transcript', async () => {
  const requests = [];
  const config = {
    consoleUrl: 'http://company.test', bearerToken: 'transport', principalToken: 'principal', workerId: 'worker-1',
    bindings: [{
      companyId: '00000000-0000-0000-0000-000000000001',
      platform: 'slack', botToken: 'xoxb-fixture', signingSecret: 'signing',
    }],
  };
  const fetchImpl = async (url, init = {}) => {
    requests.push({ url: String(url), init });
    if (String(url).includes('status=queued')) return json({ outbox: [{
      id: 'outbox-1', company_id: config.bindings[0].companyId, platform: 'slack',
      external_thread_id: 'C1:1.0', body: 'approved output',
    }] });
    if (String(url).endsWith('/claim')) return json({ claim_token: 'claim-1' });
    if (String(url) === 'https://slack.com/api/chat.postMessage') return json({ ok: true, ts: '2.0' });
    if (String(url).endsWith('/complete')) return json({ status: 'delivered', receipt_id: 'receipt-1' });
    throw new Error(`unexpected request ${url}`);
  };
  assert.equal(await processOutboxOnce(config, fetchImpl), 1);
  const claim = requests.find((request) => request.url.endsWith('/claim'));
  const send = requests.find((request) => request.url.includes('slack.com'));
  const complete = requests.find((request) => request.url.endsWith('/complete'));
  assert.equal(claim.init.headers.authorization, 'Bearer transport');
  assert.equal(claim.init.headers['x-hsm-principal-token'], 'principal');
  assert.equal(send.init.headers.authorization, 'Bearer xoxb-fixture');
  assert.deepEqual(JSON.parse(complete.init.body), {
    claimToken: 'claim-1', success: true, externalMessageId: '2.0',
    transcript: { platform: 'slack', channel: 'C1' }, artifacts: [], error: null,
    retryable: false, retryAfterMs: null,
  });
});

test('failed platform delivery is completed as failed instead of losing the claim', async () => {
  const completions = [];
  const companyId = '00000000-0000-0000-0000-000000000001';
  const config = {
    consoleUrl: 'http://company.test', bearerToken: 'transport', principalToken: 'principal', workerId: 'worker-1',
    bindings: [{ companyId, platform: 'discord', botToken: 'discord-token', publicKey: '00'.repeat(32) }],
  };
  const fetchImpl = async (url, init = {}) => {
    if (String(url).includes('status=queued')) return json({ outbox: [{
      id: 'outbox-2', company_id: companyId, platform: 'discord', external_thread_id: 'C2', body: 'output',
    }] });
    if (String(url).endsWith('/claim')) return json({ claim_token: 'claim-2' });
    if (String(url).includes('discord.com')) return json({ message: 'missing access' }, 403);
    if (String(url).endsWith('/complete')) { completions.push(JSON.parse(init.body)); return json({ status: 'failed' }); }
    throw new Error(`unexpected request ${url}`);
  };
  assert.equal(await processOutboxOnce(config, fetchImpl), 1);
  assert.equal(completions[0].success, false);
  assert.equal(completions[0].retryable, false);
  assert.match(completions[0].error, /missing access/);
});

test('explicit platform rate-limit refusals schedule a bounded governed retry', async () => {
  const completions = [];
  const companyId = '00000000-0000-0000-0000-000000000001';
  const config = {
    consoleUrl: 'http://company.test', bearerToken: 'transport', principalToken: 'principal', workerId: 'worker-1',
    bindings: [{ companyId, platform: 'telegram', botToken: 'telegram-token', webhookSecret: 'secret' }],
  };
  const fetchImpl = async (url, init = {}) => {
    if (String(url).includes('status=queued')) return json({ outbox: [{
      id: 'outbox-3', company_id: companyId, platform: 'telegram', external_thread_id: '10', body: 'output',
    }] });
    if (String(url).endsWith('/claim')) return json({ claim_token: 'claim-3', attempt: 2 });
    if (String(url).includes('telegram.org')) return json({ description: 'rate limited' }, 429);
    if (String(url).endsWith('/complete')) { completions.push(JSON.parse(init.body)); return json({ status: 'queued', retry_scheduled: true }); }
    throw new Error(`unexpected request ${url}`);
  };
  assert.equal(await processOutboxOnce(config, fetchImpl), 1);
  assert.equal(completions[0].retryable, true);
  assert.equal(completions[0].retryAfterMs, 10_000);
});

test('Telegram webhook secret is verified before normalized Company OS ingress', async () => {
  const companyId = '00000000-0000-0000-0000-000000000001';
  const ingested = [];
  const config = {
    consoleUrl: 'http://company.test', bearerToken: 'transport', principalToken: 'principal',
    bindings: [{ companyId, platform: 'telegram', botToken: 'bot', webhookSecret: 'webhook', workspaceId: 'bot-one' }],
  };
  const companyFetch = async (_url, init) => {
    ingested.push(JSON.parse(init.body));
    return json({ reused: false, receipt_id: 'receipt-1' }, 201);
  };
  const body = JSON.stringify({ update_id: 9, message: { message_id: 7, chat: { id: 4, type: 'private' }, from: { id: 2 }, text: 'hello' } });
  const path = `/webhooks/${companyId}/telegram`;
  const rejected = await invokeWebhook(config, companyFetch, { path, body });
  assert.equal(rejected.status, 401);
  const accepted = await invokeWebhook(config, companyFetch, {
    path, body, headers: { 'x-telegram-bot-api-secret-token': 'webhook' },
  });
  assert.equal(accepted.status, 200);
  assert.equal(ingested.length, 1);
  assert.equal(ingested[0].externalMessageId, '9');
});

test('Slack challenge and events use the exact signed raw body', async () => {
  const companyId = '00000000-0000-0000-0000-000000000001';
  const secret = 'slack-signing';
  const ingested = [];
  const config = {
    consoleUrl: 'http://company.test', bearerToken: 'transport', principalToken: 'principal',
    bindings: [{ companyId, platform: 'slack', botToken: 'bot', signingSecret: secret }],
  };
  const companyFetch = async (_url, init) => {
    ingested.push(JSON.parse(init.body));
    return json({ reused: false, receipt_id: 'receipt-2' }, 201);
  };
  const signed = async (payload) => {
    const rawBody = JSON.stringify(payload);
    const timestamp = '1700000000';
    const signature = `v0=${createHmac('sha256', secret).update(`v0:${timestamp}:${rawBody}`).digest('hex')}`;
    return invokeWebhook(config, companyFetch, {
      path: `/webhooks/${companyId}/slack`, body: rawBody,
      headers: { 'x-slack-request-timestamp': timestamp, 'x-slack-signature': signature },
    });
  };
  const challenge = await signed({ type: 'url_verification', challenge: 'challenge-1' });
  assert.deepEqual(challenge.json(), { challenge: 'challenge-1' });
  const event = await signed({
    type: 'event_callback', team_id: 'T1', event_id: 'Ev1',
    event: { type: 'message', channel: 'C1', user: 'U1', ts: '1.0', text: 'hello' },
  });
  assert.equal(event.status, 200);
  assert.equal(ingested.length, 1);
});

test('Discord persists a verified interaction before returning its deferred ACK', async () => {
  const companyId = '00000000-0000-0000-0000-000000000001';
  const { publicKey, privateKey } = generateKeyPairSync('ed25519');
  const rawPublicKey = publicKey.export({ format: 'der', type: 'spki' }).subarray(-32).toString('hex');
  let persisted = false;
  const config = {
    consoleUrl: 'http://company.test', bearerToken: 'transport', principalToken: 'principal',
    bindings: [{ companyId, platform: 'discord', botToken: 'bot', publicKey: rawPublicKey }],
  };
  const companyFetch = async () => { persisted = true; return json({ receipt_id: 'receipt-3' }, 201); };
  const rawBody = JSON.stringify({
    id: 'I1', application_id: 'A1', guild_id: 'G1', channel_id: 'C1', type: 2,
    member: { user: { id: 'U1' } }, data: { name: 'ask' },
  });
  const timestamp = '1700000000';
  const signature = sign(null, Buffer.from(`${timestamp}${rawBody}`), privateKey).toString('hex');
  const response = await invokeWebhook(config, companyFetch, {
    path: `/webhooks/${companyId}/discord`, body: rawBody,
    headers: { 'x-signature-timestamp': timestamp, 'x-signature-ed25519': signature },
  });
  assert.deepEqual(response.json(), { type: 5 });
  assert.equal(persisted, true);
});

test('receipt failure retries settlement without converting a delivered message into a send failure', async () => {
  const companyId = '00000000-0000-0000-0000-000000000001';
  const config = { consoleUrl: 'http://company.test', bearerToken: 'transport', principalToken: 'principal', workerId: 'worker', bindings: [{ companyId, platform: 'slack', botToken: 'fixture' }] };
  let sends = 0;
  const completions = [];
  const fetchImpl = async (url, init = {}) => {
    if (String(url).includes('status=queued')) return json({ outbox: [{ id: 'receipt-outage', company_id: companyId, platform: 'slack', external_thread_id: 'C1', body: 'hello' }] });
    if (String(url).endsWith('/claim')) return json({ claim_token: 'claim', attempt: 1 });
    if (String(url).includes('slack.com')) { sends++; return json({ ok: true, ts: 'sent-123' }); }
    if (String(url).endsWith('/complete')) {
      completions.push(JSON.parse(init.body));
      return completions.length === 1 ? json({ error: 'receipt unavailable' }, 503) : json({ status: 'delivered' });
    }
    throw new Error('unexpected fixture request');
  };
  await processOutboxOnce(config, fetchImpl).catch(() => {});
  await processOutboxOnce(config, fetchImpl).catch(() => {});
  assert.equal(sends, 1, 'receipt recovery must not repeat the external effect');
  assert.ok(completions.length >= 2, 'successful effect must be settled after outage');
  assert.ok(completions.every((value) => value.success && value.externalMessageId === 'sent-123'), 'all acknowledgements preserve the known effect');
});

test('one stalled binding cannot prevent another binding delivery', async () => {
  const a = '00000000-0000-0000-0000-000000000001';
  const b = '00000000-0000-0000-0000-000000000002';
  const config = { consoleUrl: 'http://company.test', bearerToken: 'transport', principalToken: 'principal', workerId: 'worker', requestTimeoutMs: 20, bindings: [{ companyId: a, platform: 'slack', botToken: 'fixture' }, { companyId: b, platform: 'slack', botToken: 'fixture' }] };
  let sent = false;
  const fetchImpl = async (url, init = {}) => {
    if (String(url).includes(a)) return new Promise((_resolve, reject) => init.signal?.addEventListener('abort', () => reject(init.signal.reason), { once: true }));
    if (String(url).includes('status=queued')) return json({ outbox: [{ id: 'healthy-binding', company_id: b, platform: 'slack', external_thread_id: 'C1', body: 'hello' }] });
    if (String(url).endsWith('/claim')) return json({ claim_token: 'claim' });
    if (String(url).includes('slack.com')) { sent = true; return json({ ok: true, ts: 'sent' }); }
    return json({ status: 'delivered' });
  };
  await processOutboxOnce(config, fetchImpl);
  assert.equal(sent, true, 'healthy binding must progress during another binding outage');
});

test('delivery result survives restart and is settled without another send', async () => {
  const companyId = '00000000-0000-0000-0000-000000000001';
  const directory = await mkdtemp(join(tmpdir(), 'gateway-settlement-'));
  const config = { consoleUrl: 'http://company.test', bearerToken: 'transport', principalToken: 'principal', workerId: 'worker', settlementDirectory: directory, bindings: [{ companyId, platform: 'slack', botToken: 'fixture' }] };
  let sends = 0;
  let accepting = false;
  const fetchImpl = async (url, init = {}) => {
    if (String(url).includes('status=queued')) return json({ outbox: accepting ? [] : [{ id: 'restart', company_id: companyId, platform: 'slack', external_thread_id: 'C1', body: 'hello' }] });
    if (String(url).endsWith('/claim')) return json({ claim_token: 'claim' });
    if (String(url).includes('slack.com')) { sends++; return json({ ok: true, ts: 'sent' }); }
    if (String(url).endsWith('/complete')) {
      if (!accepting) return json({ error: 'offline' }, 503);
      assert.equal(JSON.parse(init.body).externalMessageId, 'sent');
      return json({ status: 'delivered' });
    }
    throw new Error('unexpected request');
  };
  await processOutboxOnce(config, fetchImpl);
  accepting = true;
  await processOutboxOnce({ ...config }, fetchImpl);
  assert.equal(sends, 1, 'restart must preserve the effect and only replay settlement');
});

test('pending receipt settlement does not block a healthy binding or resend the known effect', async () => {
  const a = '00000000-0000-0000-0000-000000000001';
  const b = '00000000-0000-0000-0000-000000000002';
  const directory = await mkdtemp(join(tmpdir(), 'gateway-pending-isolation-'));
  const config = {
    consoleUrl: 'http://company.test', bearerToken: 'transport', principalToken: 'principal',
    workerId: 'worker', requestTimeoutMs: 1000, settlementDirectory: directory,
    bindings: [a, b].map((companyId) => ({ companyId, platform: 'slack', botToken: 'fixture' })),
  };
  let recovering = false;
  let sends = 0;
  let releaseReceipt;
  const heldReceipt = new Promise((resolve) => { releaseReceipt = resolve; });
  let reportHealthy;
  const healthy = new Promise((resolve) => { reportHealthy = resolve; });
  const fetchImpl = async (url, init = {}) => {
    const address = String(url);
    if (address.includes('status=queued')) {
      const companyId = address.includes(a) ? a : b;
      return json({ outbox: companyId === b && !recovering ? [] : [{
        id: companyId === a ? 'pending-known' : 'healthy-after-pending', company_id: companyId,
        platform: 'slack', external_thread_id: 'C1', body: companyId,
      }] });
    }
    if (address.endsWith('/claim')) return json({ claim_token: 'claim' });
    if (address.includes('slack.com')) {
      sends++;
      if (JSON.parse(init.body).text === b) reportHealthy();
      return json({ ok: true, ts: 'known-receipt' });
    }
    if (address.endsWith('/complete')) {
      if (address.includes(a)) {
        assert.equal(JSON.parse(init.body).externalMessageId, 'known-receipt');
        if (!recovering) return json({ error: 'receipt offline' }, 503);
        await heldReceipt;
      }
      return json({ status: 'delivered' });
    }
    throw new Error(`unexpected request: ${address}`);
  };
  await processOutboxOnce(config, fetchImpl);
  recovering = true;
  const run = processOutboxOnce(config, fetchImpl);
  let timer;
  try {
    await Promise.race([
      healthy,
      new Promise((_resolve, reject) => { timer = setTimeout(() => reject(new Error('healthy binding was blocked by pending settlement')), 100); }),
    ]);
    assert.equal(sends, 2, 'only the healthy binding sends; pending success is receipt-only recovery');
  } finally {
    clearTimeout(timer);
    releaseReceipt();
    await run;
  }
});
