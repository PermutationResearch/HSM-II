// A WebSocket relay that can be told to drop the connection, so the indexer's
// gap detection and backfill can be exercised for real instead of by inspection.
// Speaks ws:// downstream to the indexer and wss:// upstream to the real node.
import { createHash } from "node:crypto";
import { createServer } from "node:http";

const PORT = Number(process.env.RELAY_PORT || 8199);
const UPSTREAM = process.env.RELAY_UPSTREAM || "wss://robinhood-rpc.publicnode.com";
// Refuse the first N eth_subscribe("logs") requests with the provider's real
// wording, so the indexer's fallback-and-retry path can be exercised.
const REFUSE_LOGS = Number(process.env.RELAY_REFUSE_LOGS || 0);
let refused = 0;
const live = new Set();

function frame(payload, opcode = 0x1) {
  const body = Buffer.from(payload);
  if (body.length < 126) return Buffer.concat([Buffer.from([0x80 | opcode, body.length]), body]);
  if (body.length < 65_536) {
    const head = Buffer.alloc(4);
    head[0] = 0x80 | opcode; head[1] = 126; head.writeUInt16BE(body.length, 2);
    return Buffer.concat([head, body]);
  }
  const head = Buffer.alloc(10);
  head[0] = 0x80 | opcode; head[1] = 127; head.writeBigUInt64BE(BigInt(body.length), 2);
  return Buffer.concat([head, body]);
}

// Downstream frames are masked (the indexer is a client); unmask and yield text.
function* parse(state, chunk) {
  state.buf = state.buf ? Buffer.concat([state.buf, chunk]) : chunk;
  for (;;) {
    const b = state.buf;
    if (b.length < 2) return;
    const opcode = b[0] & 0x0f;
    const masked = (b[1] & 0x80) !== 0;
    let len = b[1] & 0x7f;
    let off = 2;
    if (len === 126) { if (b.length < off + 2) return; len = b.readUInt16BE(off); off += 2; }
    else if (len === 127) { if (b.length < off + 8) return; len = Number(b.readBigUInt64BE(off)); off += 8; }
    const key = masked ? b.subarray(off, off + 4) : null;
    if (masked) off += 4;
    if (b.length < off + len) return;
    const payload = Buffer.from(b.subarray(off, off + len));
    if (key) for (let i = 0; i < payload.length; i += 1) payload[i] ^= key[i % 4];
    state.buf = b.subarray(off + len);
    if (opcode === 0x1) yield payload.toString("utf8");
    if (opcode === 0x8) { state.closed = true; return; }
  }
}

const server = createServer((request, response) => {
  if (request.url === "/drop") {
    const n = live.size;
    for (const socket of live) socket.destroy();
    live.clear();
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify({ dropped: n }));
    return;
  }
  response.writeHead(200, { "content-type": "application/json" });
  response.end(JSON.stringify({ ok: true, connections: live.size }));
});

server.on("upgrade", (request, socket) => {
  const accept = createHash("sha1")
    .update(`${request.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
    .digest("base64");
  socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
  live.add(socket);

  const upstream = new WebSocket(UPSTREAM);
  const pending = [];
  const state = {};
  upstream.addEventListener("open", () => { for (const m of pending.splice(0)) upstream.send(m); });
  upstream.addEventListener("message", (event) => {
    if (!socket.destroyed && socket.writable) socket.write(frame(String(event.data)));
  });
  upstream.addEventListener("close", () => { live.delete(socket); socket.destroy(); });
  upstream.addEventListener("error", () => { live.delete(socket); socket.destroy(); });

  socket.on("data", (chunk) => {
    for (const text of parse(state, chunk)) {
      if (refused < REFUSE_LOGS) {
        let message = null; try { message = JSON.parse(text); } catch {}
        if (message?.method === "eth_subscribe" && message.params?.[0] === "logs") {
          refused += 1;
          socket.write(frame(JSON.stringify({ jsonrpc: "2.0", id: message.id, error: { code: -32603, message: "Internal error" } })));
          continue;
        }
      }
      if (upstream.readyState === WebSocket.OPEN) upstream.send(text);
      else pending.push(text);
    }
  });
  const close = () => { live.delete(socket); try { upstream.close(); } catch {} };
  socket.on("close", close);
  socket.on("error", close);
});

server.listen(PORT, "127.0.0.1", () => console.log(`relay listening on ${PORT} -> ${UPSTREAM}`));
