import { readFile, stat } from 'node:fs/promises';
import { createServer } from 'node:http';
import { dirname, resolve } from 'node:path';
import { boundedResponse } from './http.mjs';
import { settlementStore, saveSettlement, removeSettlement, effectKey } from './settlement.mjs';
import { createDiscordGatewayWorker } from './discord-gateway.mjs';
import {
  deliverForPlatform,
  normalizeDiscordInteraction,
  normalizeSlackEvent,
  normalizeTelegramUpdate,
  verifyDiscordRequest,
  verifySlackRequest,
  verifyTelegramRequest,
} from './transport.mjs';

const MAX_WEBHOOK_BYTES = 1024 * 1024;

function required(value, label) {
  const normalized = String(value ?? '').trim();
  if (!normalized) throw new Error(`${label} is required`);
  return normalized;
}

async function readBindings(env) {
  const bindingsFile = required(env.HSM_GATEWAY_BINDINGS_FILE, 'HSM_GATEWAY_BINDINGS_FILE');
  const path = resolve(bindingsFile);
  const fileStat = await stat(path);
  if (process.platform !== 'win32' && (fileStat.mode & 0o077) !== 0) {
    throw new Error('HSM_GATEWAY_BINDINGS_FILE must not be readable by group or other users');
  }
  const bindings = JSON.parse(await readFile(path, 'utf8'));
  if (!Array.isArray(bindings) || bindings.length === 0) throw new Error('bindings file must contain a non-empty JSON array');
  const seen = new Set();
  return bindings.map((value) => {
    const binding = {
      companyId: required(value.companyId, 'binding.companyId'),
      platform: required(value.platform, 'binding.platform').toLowerCase(),
      botToken: String(value.botToken ?? '').trim(),
      webhookSecret: String(value.webhookSecret ?? '').trim(),
      signingSecret: String(value.signingSecret ?? '').trim(),
      publicKey: String(value.publicKey ?? '').trim(),
      workspaceId: String(value.workspaceId ?? value.platform ?? '').trim(),
      discordGatewayEnabled: value.discordGatewayEnabled !== false,
      discordGatewayUrl: String(value.discordGatewayUrl ?? '').trim(),
      discordGatewayIntents: value.discordGatewayIntents == null ? undefined : Number(value.discordGatewayIntents),
    };
    if (!['telegram', 'discord', 'slack'].includes(binding.platform)) throw new Error(`unsupported platform ${binding.platform}`);
    if (!binding.botToken) throw new Error(`${binding.platform} binding.botToken is required`);
    if (binding.platform === 'telegram' && !binding.webhookSecret) throw new Error('telegram binding.webhookSecret is required');
    if (binding.platform === 'slack' && !binding.signingSecret) throw new Error('slack binding.signingSecret is required');
    if (binding.platform === 'discord' && !binding.publicKey) throw new Error('discord binding.publicKey is required');
    const key = `${binding.companyId}:${binding.platform}`;
    if (seen.has(key)) throw new Error(`duplicate gateway binding ${key}`);
    seen.add(key);
    return binding;
  });
}

export async function loadConfig(env = process.env) {
  return {
    consoleUrl: required(env.HSM_CONSOLE_URL ?? 'http://127.0.0.1:3847', 'HSM_CONSOLE_URL').replace(/\/$/, ''),
    bearerToken: required(env.HSM_COMPANY_API_BEARER_TOKEN ?? env.HSM_COMPANY_API_TOKEN, 'HSM_COMPANY_API_BEARER_TOKEN'),
    principalToken: required(env.HSM_PRINCIPAL_TOKEN, 'HSM_PRINCIPAL_TOKEN'),
    host: String(env.HSM_GATEWAY_BIND_HOST ?? '127.0.0.1'),
    port: Number(env.HSM_GATEWAY_PORT ?? 3851),
    pollMs: Math.max(250, Number(env.HSM_GATEWAY_POLL_MS ?? 2000)),
    requestTimeoutMs: Math.max(1, Number(env.HSM_GATEWAY_REQUEST_TIMEOUT_MS ?? 30_000)),
    settlementDirectory: resolve(env.HSM_GATEWAY_SETTLEMENT_DIRECTORY ?? `${dirname(resolve(env.HSM_GATEWAY_BINDINGS_FILE))}/gateway-settlements`),
    workerId: String(env.HSM_GATEWAY_WORKER_ID ?? `gateway-transport-${process.pid}`),
    bindings: await readBindings(env),
  };
}

function companyHeaders(config, includeJson = false) {
  return {
    authorization: `Bearer ${config.bearerToken}`,
    'x-hsm-principal-token': config.principalToken,
    ...(includeJson ? { 'content-type': 'application/json' } : {}),
  };
}

async function companyRequest(config, path, init = {}, fetchImpl = fetch) {
  const { response, text } = await boundedResponse(fetchImpl, `${config.consoleUrl}${path}`, {
    ...init,
    headers: { ...companyHeaders(config, init.body != null), ...(init.headers ?? {}) },
  }, config.requestTimeoutMs ?? 30_000);
  let body = {};
  try { body = text ? JSON.parse(text) : {}; } catch { body = { raw: text.slice(0, 512) }; }
  if (!response.ok) throw new Error(`Company OS ${init.method ?? 'GET'} ${path} failed (${response.status}): ${body.error ?? text.slice(0, 256)}`);
  return body;
}

export function ingestMessage(config, binding, message, fetchImpl = fetch) {
  return companyRequest(config, `/api/company/companies/${binding.companyId}/gateway/inbound`, {
    method: 'POST', body: JSON.stringify(message),
  }, fetchImpl);
}

function jsonResponse(res, status, body) {
  const encoded = JSON.stringify(body);
  res.writeHead(status, { 'content-type': 'application/json', 'content-length': Buffer.byteLength(encoded) });
  res.end(encoded);
}

async function readRawBody(req) {
  const chunks = [];
  let bytes = 0;
  for await (const chunk of req) {
    bytes += chunk.length;
    if (bytes > MAX_WEBHOOK_BYTES) throw Object.assign(new Error('webhook body exceeds 1 MiB'), { statusCode: 413 });
    chunks.push(chunk);
  }
  return Buffer.concat(chunks).toString('utf8');
}

function bindingFor(config, companyId, platform) {
  return config.bindings.find((candidate) => candidate.companyId === companyId && candidate.platform === platform);
}

export async function handleWebhook(config, req, res, fetchImpl = fetch, now = Date.now()) {
  if (req.method === 'GET' && req.url === '/healthz') return jsonResponse(res, 200, { ok: true, bindings: config.bindings.length });
  const match = /^\/webhooks\/([0-9a-f-]{36})\/(telegram|discord|slack)$/.exec(req.url ?? '');
  if (req.method !== 'POST' || !match) return jsonResponse(res, 404, { error: 'not found' });
  const [, companyId, platform] = match;
  const binding = bindingFor(config, companyId, platform);
  if (!binding) return jsonResponse(res, 404, { error: 'gateway binding not found' });
  try {
    const rawBody = await readRawBody(req);
    if (platform === 'telegram' && !verifyTelegramRequest({
      suppliedSecret: req.headers['x-telegram-bot-api-secret-token'], webhookSecret: binding.webhookSecret,
    })) return jsonResponse(res, 401, { error: 'invalid Telegram webhook secret' });
    if (platform === 'slack' && !verifySlackRequest({
      rawBody,
      timestamp: req.headers['x-slack-request-timestamp'],
      signature: req.headers['x-slack-signature'],
      signingSecret: binding.signingSecret,
      now,
    })) return jsonResponse(res, 401, { error: 'invalid Slack request signature' });
    if (platform === 'discord' && !verifyDiscordRequest({
      rawBody,
      timestamp: req.headers['x-signature-timestamp'],
      signature: req.headers['x-signature-ed25519'],
      publicKey: binding.publicKey,
    })) return jsonResponse(res, 401, { error: 'invalid Discord request signature' });

    const payload = JSON.parse(rawBody);
    if (platform === 'slack' && payload.type === 'url_verification') return jsonResponse(res, 200, { challenge: payload.challenge });
    if (platform === 'discord' && payload.type === 1) return jsonResponse(res, 200, { type: 1 });
    const message = platform === 'telegram'
      ? normalizeTelegramUpdate(payload, binding.workspaceId)
      : platform === 'slack'
        ? normalizeSlackEvent(payload)
        : normalizeDiscordInteraction(payload);
    if (!message) return jsonResponse(res, 200, { accepted: false, ignored: true });

    if (platform === 'discord') {
      // Persist before acknowledging. An early deferred ACK followed by a
      // process crash would make Discord stop retrying an interaction that
      // never reached the Company OS ledger.
      await ingestMessage(config, binding, message, fetchImpl);
      jsonResponse(res, 200, { type: 5 });
      return;
    }
    const receipt = await ingestMessage(config, binding, message, fetchImpl);
    return jsonResponse(res, 200, { accepted: true, reused: Boolean(receipt.reused), receiptId: receipt.receipt_id });
  } catch (error) {
    console.error('gateway webhook failed:', error.message);
    if (!res.headersSent) return jsonResponse(res, error.statusCode ?? 500, { error: 'gateway webhook processing failed' });
  }
}

async function complete(config, item, claimToken, result, fetchImpl, signal) {
  return companyRequest(config, `/api/company/companies/${item.company_id}/gateway/outbox/${item.id}/complete`, {
    method: 'POST', signal,
    body: JSON.stringify({
      claimToken,
      success: result.success,
      externalMessageId: result.externalMessageId ?? null,
      transcript: result.transcript ?? {},
      artifacts: result.artifacts ?? [],
      error: result.error ?? null,
      retryable: result.retryable ?? false,
      retryAfterMs: result.retryAfterMs ?? null,
    }),
  }, fetchImpl);
}

export async function processOutboxOnce(config, fetchImpl = fetch, signal) {
  const records = await settlementStore(config);
  const handled = new Set();
  let processed = 0;
  // Reserve every journal identity before any polling starts. Recovery and
  // polling may overlap, but a prepared effect can never be sent again.
  const pending = [...records];
  for (const [key] of pending) handled.add(key);
  const receiptQueue = pending.values();
  // Bound receipt recovery concurrency independently of binding polls. Each
  // request retains the configured deadline and all lanes are joined below.
  const recoverReceipt = async () => {
    for (const [key, record] of receiptQueue) {
      const result = record.result ?? {
        success: false, retryable: false, error: 'delivery outcome unknown; manual reconciliation required',
        transcript: { platform: record.item.platform, delivery_unknown: true },
      };
      try {
        await complete(config, record.item, record.claimToken, result, fetchImpl, signal);
        await removeSettlement(config, records, key);
      } catch (error) { console.error('gateway settlement pending:', error.message); }
    }
  };
  const recovery = Array.from({ length: Math.min(4, pending.length) }, recoverReceipt);
  await Promise.all([...recovery, ...config.bindings.map(async (binding) => {
    try {
      const listed = await companyRequest(config, `/api/company/companies/${binding.companyId}/gateway/outbox?status=queued&limit=50`, { signal }, fetchImpl);
      for (const item of listed.outbox ?? []) {
        if (signal?.aborted) break;
        const key = effectKey(item);
        if (item.platform !== binding.platform || handled.has(key) || records.has(key)) continue;
        const claim = await companyRequest(config, `/api/company/companies/${binding.companyId}/gateway/outbox/${item.id}/claim`, {
          method: 'POST', body: JSON.stringify({ worker_id: config.workerId }), signal,
        }, fetchImpl);
        const record = { item: { id: item.id, company_id: item.company_id, platform: item.platform }, claimToken: claim.claim_token };
        await saveSettlement(config, records, record);
        let result;
        try {
          const delivered = await deliverForPlatform(binding, item, fetchImpl, { signal, timeoutMs: config.requestTimeoutMs });
          result = { success: true, ...delivered };
        } catch (error) {
          result = { success: false, error: error.message, retryable: error.retryable === true,
            retryAfterMs: error.retryAfterMs ?? Math.min(300_000, 5_000 * (2 ** Math.max(0, (claim.attempt ?? 1) - 1))),
            transcript: { platform: item.platform, transport_error: true, delivery_unknown: error.deliveryUnknown ?? (error.retryable == null) },
          };
        }
        await saveSettlement(config, records, { ...record, result });
        // Publication failure leaves a durable result for receipt-only recovery.
        await complete(config, item, claim.claim_token, result, fetchImpl, signal);
        await removeSettlement(config, records, key);
        processed += 1;
      }
    } catch (error) {
      if (!signal?.aborted) console.error('gateway binding poll failed:', error.message);
    }
  })]);
  return processed;
}

export function startWorker(config, fetchImpl = fetch) {
  const controller = new AbortController();
  const completion = (async () => {
    while (!controller.signal.aborted) {
      try { await processOutboxOnce(config, fetchImpl, controller.signal); }
      catch (error) { if (!controller.signal.aborted) console.error('gateway outbox poll failed:', error.message); }
      if (controller.signal.aborted) break;
      await new Promise((resolveWait) => {
        const done = () => { clearTimeout(timer); controller.signal.removeEventListener('abort', done); resolveWait(); };
        const timer = setTimeout(done, config.pollMs);
        controller.signal.addEventListener('abort', done, { once: true });
      });
    }
  })();
  return async () => { controller.abort(new Error('gateway worker stopped')); await completion; };
}

export function startDiscordGatewayWorkers(config, dependencies = {}) {
  const workers = config.bindings
    .filter((binding) => binding.platform === 'discord' && binding.discordGatewayEnabled)
    .map((binding) => createDiscordGatewayWorker({
      binding,
      ingest: (activeBinding, message) => ingestMessage(config, activeBinding, message, dependencies.fetchImpl ?? fetch),
      ...dependencies,
    }));
  for (const worker of workers) {
    void worker.start().catch((error) => console.error('Discord gateway startup failed:', error.message));
  }
  return () => workers.forEach((worker) => worker.stop());
}

async function main() {
  const config = await loadConfig();
  if (process.argv.includes('--config-check')) {
    console.log(JSON.stringify({ ok: true, bindings: config.bindings.map(({ companyId, platform }) => ({ companyId, platform })) }));
    return;
  }
  const server = createServer((req, res) => void handleWebhook(config, req, res));
  const stopWorker = startWorker(config);
  const stopDiscordGateways = startDiscordGatewayWorkers(config);
  server.listen(config.port, config.host, () => console.log(`Company OS gateway transports listening on http://${config.host}:${config.port}`));
  const stop = async () => { stopDiscordGateways(); await stopWorker(); server.close(() => process.exit(0)); };
  process.on('SIGINT', stop);
  process.on('SIGTERM', stop);
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch((error) => { console.error(`gateway transport fatal: ${error.message}`); process.exit(1); });
}
