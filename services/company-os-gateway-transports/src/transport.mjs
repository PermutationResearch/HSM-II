import { boundedResponse } from './http.mjs';
import { createHash, createHmac, createPublicKey, timingSafeEqual, verify as verifySignature } from 'node:crypto';

const DISCORD_ED25519_SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');
const MAX_CLOCK_SKEW_SECONDS = 300;

function nonEmpty(value, label) {
  const normalized = String(value ?? '').trim();
  if (!normalized) throw new Error(`${label} is required`);
  return normalized;
}

function safeEqual(left, right) {
  const a = Buffer.from(String(left));
  const b = Buffer.from(String(right));
  return a.length === b.length && timingSafeEqual(a, b);
}

export function verifySlackRequest({ rawBody, timestamp, signature, signingSecret, now = Date.now() }) {
  const parsedTimestamp = Number(timestamp);
  if (!Number.isFinite(parsedTimestamp)) return false;
  if (Math.abs(Math.floor(now / 1000) - parsedTimestamp) > MAX_CLOCK_SKEW_SECONDS) return false;
  const expected = `v0=${createHmac('sha256', signingSecret)
    .update(`v0:${timestamp}:${rawBody}`)
    .digest('hex')}`;
  return safeEqual(expected, signature);
}

export function verifyTelegramRequest({ suppliedSecret, webhookSecret }) {
  return Boolean(webhookSecret) && safeEqual(suppliedSecret ?? '', webhookSecret);
}

export function verifyDiscordRequest({ rawBody, timestamp, signature, publicKey }) {
  try {
    const rawKey = Buffer.from(publicKey, 'hex');
    const signatureBytes = Buffer.from(signature, 'hex');
    if (rawKey.length !== 32 || signatureBytes.length !== 64 || !timestamp) return false;
    const key = createPublicKey({
      key: Buffer.concat([DISCORD_ED25519_SPKI_PREFIX, rawKey]),
      format: 'der',
      type: 'spki',
    });
    return verifySignature(null, Buffer.from(`${timestamp}${rawBody}`), key, signatureBytes);
  } catch {
    return false;
  }
}

function slackText(event) {
  if (typeof event.text === 'string' && event.text.trim()) return event.text.trim();
  return '[Slack event without text]';
}

export function normalizeSlackEvent(payload) {
  if (payload?.type !== 'event_callback') return null;
  const event = payload.event ?? {};
  if (!['message', 'app_mention'].includes(event.type)) return null;
  if (event.subtype && event.subtype !== 'file_share') return null;
  if (event.bot_id || event.user === payload?.authorizations?.[0]?.user_id) return null;
  const channel = nonEmpty(event.channel, 'Slack event.channel');
  const eventId = nonEmpty(payload.event_id ?? event.client_msg_id ?? event.ts, 'Slack event id');
  const threadTs = String(event.thread_ts ?? event.ts ?? '').trim();
  return {
    platform: 'slack',
    externalWorkspaceId: nonEmpty(payload.team_id, 'Slack team_id'),
    externalThreadId: threadTs ? `${channel}:${threadTs}` : channel,
    externalMessageId: eventId,
    senderRef: String(event.user ?? event.bot_id ?? 'slack:unknown'),
    text: slackText(event),
    metadata: {
      event_type: event.type,
      channel,
      event_ts: event.event_ts ?? event.ts ?? null,
      files: Array.isArray(event.files) ? event.files.map((file) => ({ id: file.id, mimetype: file.mimetype })) : [],
    },
    artifactRefs: Array.isArray(event.files) ? event.files.map((file) => `slack:file:${file.id}`) : [],
  };
}

export function normalizeTelegramUpdate(payload, workspaceId = 'telegram') {
  const message = payload?.message ?? payload?.edited_message ?? payload?.channel_post ?? payload?.edited_channel_post;
  if (!message) return null;
  const chatId = nonEmpty(message.chat?.id, 'Telegram message.chat.id');
  const topicId = message.message_thread_id == null ? '' : String(message.message_thread_id);
  const text = String(message.text ?? message.caption ?? '').trim() || '[Telegram media message]';
  const sender = message.from ?? message.sender_chat ?? {};
  const artifactRefs = [];
  if (Array.isArray(message.photo) && message.photo.length) artifactRefs.push(`telegram:file:${message.photo.at(-1).file_id}`);
  for (const kind of ['document', 'audio', 'voice', 'video', 'animation', 'sticker']) {
    if (message[kind]?.file_id) artifactRefs.push(`telegram:file:${message[kind].file_id}`);
  }
  return {
    platform: 'telegram',
    externalWorkspaceId: String(workspaceId),
    externalThreadId: topicId ? `${chatId}:${topicId}` : chatId,
    externalMessageId: nonEmpty(payload.update_id ?? message.message_id, 'Telegram update id'),
    senderRef: String(sender.id ?? sender.username ?? 'telegram:unknown'),
    text,
    metadata: {
      chat_type: message.chat?.type ?? null,
      message_id: message.message_id ?? null,
      media_group_id: message.media_group_id ?? null,
    },
    artifactRefs,
  };
}

function discordOptionText(options = []) {
  return options
    .map((option) => option.options ? `${option.name} ${discordOptionText(option.options)}` : `${option.name}=${option.value}`)
    .join(' ')
    .trim();
}

export function normalizeDiscordInteraction(payload) {
  if (![2, 3, 5].includes(payload?.type)) return null;
  const user = payload.member?.user ?? payload.user ?? {};
  const channelId = nonEmpty(payload.channel_id, 'Discord channel_id');
  const command = payload.type === 2
    ? `/${payload.data?.name ?? 'command'} ${discordOptionText(payload.data?.options)}`.trim()
    : String(payload.data?.value ?? payload.data?.custom_id ?? '').trim();
  return {
    platform: 'discord',
    externalWorkspaceId: String(payload.guild_id ?? payload.application_id ?? 'discord-dm'),
    externalThreadId: channelId,
    externalMessageId: nonEmpty(payload.id, 'Discord interaction id'),
    senderRef: String(user.id ?? user.username ?? 'discord:unknown'),
    text: command || '[Discord interaction]',
    metadata: {
      interaction_type: payload.type,
      command_name: payload.data?.name ?? null,
      token_hash: payload.token ? `sha256:${createHash('sha256').update(payload.token).digest('hex')}` : null,
    },
    artifactRefs: [],
  };
}

export function normalizeDiscordMessage(payload) {
  if (payload?.author?.bot || payload?.webhook_id) return null;
  const channelId = nonEmpty(payload?.channel_id, 'Discord message.channel_id');
  const author = payload.author ?? {};
  const attachments = Array.isArray(payload.attachments) ? payload.attachments : [];
  const text = String(payload.content ?? '').trim() || '[Discord media message]';
  return {
    platform: 'discord',
    externalWorkspaceId: String(payload.guild_id ?? 'discord-dm'),
    externalThreadId: channelId,
    externalMessageId: nonEmpty(payload.id, 'Discord message.id'),
    senderRef: String(author.id ?? author.username ?? 'discord:unknown'),
    text,
    metadata: {
      event_type: 'MESSAGE_CREATE',
      channel_id: channelId,
      message_reference_id: payload.message_reference?.message_id ?? null,
      attachments: attachments.map((attachment) => ({
        id: attachment.id,
        filename: attachment.filename,
        content_type: attachment.content_type ?? null,
        size: attachment.size ?? null,
      })),
    },
    artifactRefs: attachments
      .filter((attachment) => attachment?.id)
      .map((attachment) => `discord:attachment:${attachment.id}`),
  };
}

function splitDestination(destination) {
  const [id, thread] = String(destination).split(':', 2);
  return { id, thread: thread || null };
}

function unconfirmedDelivery() {
  const error = new Error('platform delivery returned no verifiable message receipt; reconcile before resubmitting');
  error.retryable = false;
  error.deliveryUnknown = true;
  return error;
}

function receiptId(value) {
  if (typeof value !== 'string' || !value.trim()) throw unconfirmedDelivery();
  return value;
}

async function platformJson(fetchImpl, url, init, options = {}) {
  const { response, text } = await boundedResponse(fetchImpl, url, { ...init, signal: options.signal }, options.timeoutMs ?? 30_000);
  let body = {};
  try { body = text ? JSON.parse(text) : {}; } catch { body = { raw: text.slice(0, 512) }; }
  if (!body || typeof body !== 'object' || Array.isArray(body)) {
    if (response.ok) throw unconfirmedDelivery();
    body = {};
  }
  if (!response.ok || body.ok === false) {
    const detail = body.error ?? body.message ?? `${response.status} ${response.statusText}`;
    const error = new Error(`platform delivery failed: ${detail}`);
    // A 5xx may be emitted after the upstream effect. Only an explicit
    // rate-limit refusal authorizes automatic resubmission.
    error.retryable = response.status === 429;
    error.deliveryUnknown = response.status >= 500;
    const retryAfter = Number(response.headers.get('retry-after'));
    if (Number.isFinite(retryAfter) && retryAfter > 0) error.retryAfterMs = retryAfter * 1000;
    throw error;
  }
  return body;
}

export async function deliverTelegram(binding, item, fetchImpl = fetch, options = {}) {
  const { id: chatId, thread: messageThreadId } = splitDestination(item.external_thread_id);
  const payload = { chat_id: chatId, text: item.body };
  if (messageThreadId) payload.message_thread_id = Number(messageThreadId);
  const body = await platformJson(fetchImpl, `https://api.telegram.org/bot${binding.botToken}/sendMessage`, {
    method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(payload),
  }, options);
  if (body.ok !== true || !Number.isSafeInteger(body.result?.message_id) || body.result.message_id <= 0) throw unconfirmedDelivery();
  return { externalMessageId: String(body.result.message_id), transcript: { platform: 'telegram', chat_id: chatId } };
}

export async function deliverSlack(binding, item, fetchImpl = fetch, options = {}) {
  const { id: channel, thread: threadTs } = splitDestination(item.external_thread_id);
  const payload = { channel, text: item.body };
  if (threadTs) payload.thread_ts = threadTs;
  const body = await platformJson(fetchImpl, 'https://slack.com/api/chat.postMessage', {
    method: 'POST',
    headers: { authorization: `Bearer ${binding.botToken}`, 'content-type': 'application/json; charset=utf-8' },
    body: JSON.stringify(payload),
  }, options);
  if (body.ok !== true) throw unconfirmedDelivery();
  return { externalMessageId: receiptId(body.ts), transcript: { platform: 'slack', channel } };
}

export async function deliverDiscord(binding, item, fetchImpl = fetch, options = {}) {
  const channelId = nonEmpty(item.external_thread_id, 'Discord channel id');
  const body = await platformJson(fetchImpl, `https://discord.com/api/v10/channels/${encodeURIComponent(channelId)}/messages`, {
    method: 'POST',
    headers: { authorization: `Bot ${binding.botToken}`, 'content-type': 'application/json' },
    body: JSON.stringify({ content: item.body }),
  }, options);
  return { externalMessageId: receiptId(body.id), transcript: { platform: 'discord', channel_id: channelId } };
}

export function deliverForPlatform(binding, item, fetchImpl = fetch, options = {}) {
  if (binding.platform === 'telegram') return deliverTelegram(binding, item, fetchImpl, options);
  if (binding.platform === 'slack') return deliverSlack(binding, item, fetchImpl, options);
  if (binding.platform === 'discord') return deliverDiscord(binding, item, fetchImpl, options);
  throw new Error(`unsupported transport platform ${binding.platform}`);
}
