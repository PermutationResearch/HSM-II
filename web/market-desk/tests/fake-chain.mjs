// A local stand-in for a Robinhood Chain RPC: JSON-RPC over HTTP (single and
// batch) plus a WebSocket that accepts eth_subscribe for newHeads and logs.
// Tests drive it directly (push heads, push logs, go silent) with no network.
import { createHash } from "node:crypto";
import { createServer } from "node:http";

const hex = (n) => `0x${n.toString(16)}`;
export const blockHash = (n) => `0x${n.toString(16).padStart(64, "0")}`;

function frame(text) {
  const body = Buffer.from(text);
  if (body.length < 126) return Buffer.concat([Buffer.from([0x81, body.length]), body]);
  if (body.length < 65_536) { const head = Buffer.alloc(4); head[0] = 0x81; head[1] = 126; head.writeUInt16BE(body.length, 2); return Buffer.concat([head, body]); }
  const head = Buffer.alloc(10); head[0] = 0x81; head[1] = 127; head.writeBigUInt64BE(BigInt(body.length), 2); return Buffer.concat([head, body]);
}

function* clientFrames(state, chunk) {
  state.buffer = state.buffer ? Buffer.concat([state.buffer, chunk]) : chunk;
  for (;;) {
    const b = state.buffer;
    if (b.length < 2) return;
    const opcode = b[0] & 0x0f, masked = (b[1] & 0x80) !== 0;
    let length = b[1] & 0x7f, offset = 2;
    if (length === 126) { if (b.length < 4) return; length = b.readUInt16BE(2); offset = 4; }
    else if (length === 127) { if (b.length < 10) return; length = Number(b.readBigUInt64BE(2)); offset = 10; }
    const key = masked ? b.subarray(offset, offset + 4) : null;
    if (masked) offset += 4;
    if (b.length < offset + length) return;
    const payload = Buffer.from(b.subarray(offset, offset + length));
    if (key) for (let i = 0; i < payload.length; i++) payload[i] ^= key[i % 4];
    state.buffer = b.subarray(offset + length);
    yield { opcode, text: payload.toString() };
  }
}

export async function startFakeChain({ chainId = 4663, head = 1_000 } = {}) {
  const chain = { head, connections: 0, sockets: new Set(), rpcCalls: 0 };
  const block = (n) => ({ number: hex(n), hash: blockHash(n), parentHash: blockHash(n - 1), timestamp: hex(1_756_000_000 + n), transactions: [], logsBloom: "0x" });
  const answer = ({ id, method, params = [] }) => {
    chain.rpcCalls += 1;
    const result = (() => {
      switch (method) {
        case "eth_chainId": return hex(chainId);
        case "eth_blockNumber": return hex(chain.head);
        case "eth_getBlockByNumber": {
          const tag = params[0];
          const n = tag === "latest" || tag === "pending" ? chain.head : tag === "safe" ? chain.head - 20 : tag === "finalized" ? chain.head - 40 : Number.parseInt(tag, 16);
          return Number.isFinite(n) && n <= chain.head ? block(n) : null;
        }
        case "eth_getBlockByHash": { const n = Number.parseInt(String(params[0]).slice(2), 16); return block(n); }
        case "eth_getLogs": return [];
        case "eth_call": return "0x";
        default: return null;
      }
    })();
    return { jsonrpc: "2.0", id, result };
  };
  const server = createServer((request, response) => {
    const chunks = [];
    request.on("data", (c) => chunks.push(c));
    request.on("end", () => {
      let body; try { body = JSON.parse(Buffer.concat(chunks).toString() || "null"); } catch { body = null; }
      const out = Array.isArray(body) ? body.map(answer) : body ? answer(body) : { jsonrpc: "2.0", id: null, error: { code: -32700, message: "parse error" } };
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify(out));
    });
  });
  server.on("upgrade", (request, socket) => {
    const accept = createHash("sha1").update(`${request.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest("base64");
    socket.write(["HTTP/1.1 101 Switching Protocols", "Upgrade: websocket", "Connection: Upgrade", `Sec-WebSocket-Accept: ${accept}`, "\r\n"].join("\r\n"));
    chain.connections += 1;
    const peer = { socket, subscriptions: {} };
    chain.sockets.add(peer);
    const state = {};
    socket.on("data", (chunk) => {
      for (const { opcode, text } of clientFrames(state, chunk)) {
        if (opcode === 0x8) { socket.end(); return; }
        if (opcode !== 0x1) continue;
        const message = JSON.parse(text);
        if (message.method === "eth_subscribe") {
          const kind = message.params?.[0];
          const id = kind === "newHeads" ? "0xheads" : "0xlogs";
          peer.subscriptions[kind] = id;
          socket.write(frame(JSON.stringify({ jsonrpc: "2.0", id: message.id, result: id })));
        }
      }
    });
    const drop = () => chain.sockets.delete(peer);
    socket.on("close", drop); socket.on("error", drop);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  const send = (kind, result) => {
    for (const peer of chain.sockets) {
      const subscription = peer.subscriptions[kind];
      if (subscription) peer.socket.write(frame(JSON.stringify({ jsonrpc: "2.0", method: "eth_subscription", params: { subscription, result } })));
    }
  };
  return {
    chain, url: `http://127.0.0.1:${port}`, wsUrl: `ws://127.0.0.1:${port}`,
    pushHead(n = chain.head + 1) { chain.head = Math.max(chain.head, n); send("newHeads", block(n)); },
    pushLog(log) { send("logs", log); },
    subscribed: (kind) => [...chain.sockets].some((peer) => peer.subscriptions[kind]),
    close: () => new Promise((resolve) => { for (const peer of chain.sockets) peer.socket.destroy(); server.close(resolve); }),
  };
}
