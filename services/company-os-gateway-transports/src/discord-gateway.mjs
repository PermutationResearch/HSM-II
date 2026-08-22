import { normalizeDiscordMessage } from './transport.mjs';

const DISCORD_GATEWAY_API = 'https://discord.com/api/v10/gateway/bot';
const DISCORD_GATEWAY_VERSION = 10;

export const DISCORD_GATEWAY_INTENTS =
  (1 << 0) // GUILDS
  | (1 << 9) // GUILD_MESSAGES
  | (1 << 12) // DIRECT_MESSAGES
  | (1 << 15); // MESSAGE_CONTENT

function gatewaySocketUrl(baseUrl) {
  const url = new URL(baseUrl);
  url.searchParams.set('v', String(DISCORD_GATEWAY_VERSION));
  url.searchParams.set('encoding', 'json');
  return url.toString();
}

function decodeSocketData(data) {
  if (typeof data === 'string') return data;
  if (Buffer.isBuffer(data)) return data.toString('utf8');
  if (data instanceof ArrayBuffer) return Buffer.from(data).toString('utf8');
  if (ArrayBuffer.isView(data)) return Buffer.from(data.buffer, data.byteOffset, data.byteLength).toString('utf8');
  return String(data);
}

async function discoverGateway(binding, fetchImpl) {
  if (binding.discordGatewayUrl) return gatewaySocketUrl(binding.discordGatewayUrl);
  const response = await fetchImpl(DISCORD_GATEWAY_API, {
    headers: { authorization: `Bot ${binding.botToken}` },
  });
  const body = await response.json().catch(() => ({}));
  if (!response.ok || !body.url) {
    throw new Error(`Discord gateway discovery failed (${response.status})`);
  }
  return gatewaySocketUrl(body.url);
}

export function createDiscordGatewayWorker({
  binding,
  ingest,
  fetchImpl = fetch,
  WebSocketImpl = globalThis.WebSocket,
  setTimeoutImpl = setTimeout,
  clearTimeoutImpl = clearTimeout,
  setIntervalImpl = setInterval,
  clearIntervalImpl = clearInterval,
  random = Math.random,
  logger = console,
}) {
  if (typeof ingest !== 'function') throw new Error('Discord gateway ingest callback is required');

  let socket = null;
  let stopped = false;
  let sequence = null;
  let sessionId = null;
  let resumeGatewayUrl = null;
  let heartbeatTimer = null;
  let reconnectTimer = null;
  let awaitingHeartbeatAck = false;
  let reconnectAttempts = 0;

  function send(op, d) {
    if (!socket || socket.readyState !== 1) throw new Error('Discord gateway socket is not open');
    socket.send(JSON.stringify({ op, d }));
  }

  function stopHeartbeat() {
    if (heartbeatTimer != null) clearIntervalImpl(heartbeatTimer);
    heartbeatTimer = null;
    awaitingHeartbeatAck = false;
  }

  function heartbeat() {
    if (awaitingHeartbeatAck) {
      socket?.close(4000, 'heartbeat acknowledgement timeout');
      return;
    }
    awaitingHeartbeatAck = true;
    send(1, sequence);
  }

  function identifyOrResume() {
    if (sessionId && sequence != null) {
      send(6, { token: binding.botToken, session_id: sessionId, seq: sequence });
      return;
    }
    send(2, {
      token: binding.botToken,
      intents: binding.discordGatewayIntents ?? DISCORD_GATEWAY_INTENTS,
      properties: { os: process.platform, browser: 'hsm-company-os', device: 'hsm-company-os' },
    });
  }

  async function handlePayload(payload) {
    if (Number.isInteger(payload?.s)) sequence = payload.s;
    switch (payload?.op) {
      case 0:
        if (payload.t === 'READY') {
          sessionId = payload.d?.session_id ?? null;
          resumeGatewayUrl = payload.d?.resume_gateway_url ?? null;
          reconnectAttempts = 0;
        } else if (payload.t === 'RESUMED') {
          reconnectAttempts = 0;
        } else if (payload.t === 'MESSAGE_CREATE') {
          const message = normalizeDiscordMessage(payload.d);
          if (message) await ingest(binding, message);
        }
        break;
      case 1:
        heartbeat();
        break;
      case 7:
        socket?.close(4000, 'server requested reconnect');
        break;
      case 9:
        if (payload.d !== true) {
          sequence = null;
          sessionId = null;
          resumeGatewayUrl = null;
        }
        socket?.close(4000, 'invalid session');
        break;
      case 10: {
        stopHeartbeat();
        const interval = Number(payload.d?.heartbeat_interval);
        if (!Number.isFinite(interval) || interval < 1000) throw new Error('Discord gateway sent an invalid heartbeat interval');
        identifyOrResume();
        heartbeatTimer = setIntervalImpl(heartbeat, interval);
        break;
      }
      case 11:
        awaitingHeartbeatAck = false;
        break;
      default:
        break;
    }
  }

  function scheduleReconnect() {
    if (stopped || reconnectTimer != null) return;
    const exponential = Math.min(30_000, 1_000 * (2 ** Math.min(reconnectAttempts, 5)));
    const delay = Math.floor(exponential * (0.8 + (random() * 0.4)));
    reconnectAttempts += 1;
    reconnectTimer = setTimeoutImpl(() => {
      reconnectTimer = null;
      void connect().catch((error) => {
        logger.error('Discord gateway reconnect failed:', error.message);
        scheduleReconnect();
      });
    }, delay);
  }

  async function connect() {
    if (stopped) return;
    if (typeof WebSocketImpl !== 'function') throw new Error('this Node runtime does not provide WebSocket support');
    const url = gatewaySocketUrl(resumeGatewayUrl ?? await discoverGateway(binding, fetchImpl));
    const connected = new WebSocketImpl(url);
    socket = connected;
    connected.addEventListener('message', (event) => {
      void (async () => {
        try {
          await handlePayload(JSON.parse(decodeSocketData(event.data)));
        } catch (error) {
          logger.error('Discord gateway payload failed:', error.message);
          connected.close(4002, 'invalid gateway payload');
        }
      })();
    });
    connected.addEventListener('error', () => {
      logger.error('Discord gateway socket error');
    });
    connected.addEventListener('close', () => {
      if (socket === connected) socket = null;
      stopHeartbeat();
      scheduleReconnect();
    });
  }

  async function start() {
    stopped = false;
    await connect();
  }

  function stop() {
    stopped = true;
    stopHeartbeat();
    if (reconnectTimer != null) clearTimeoutImpl(reconnectTimer);
    reconnectTimer = null;
    socket?.close(1000, 'Company OS gateway stopping');
    socket = null;
  }

  return {
    start,
    stop,
    handlePayload,
    state: () => ({ sequence, sessionId, resumeGatewayUrl, reconnectAttempts, connected: socket != null }),
  };
}
