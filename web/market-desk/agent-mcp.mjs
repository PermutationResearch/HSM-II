// Read-only MCP endpoint (Streamable HTTP, stateless JSON responses).
//
// One POST carries one JSON-RPC message. The server answers `initialize`,
// `ping`, `tools/list` and `tools/call`; notifications get 202 with no body.
// There are no sessions, no server-initiated messages and no SSE stream, so
// GET is 405. Every tool is read-only public data (see agent-tools.mjs).
//
// Pure where it matters: `handleMcpMessage` maps a parsed message to a reply
// and is what the tests drive; `createMcpHttpHandler` is the thin HTTP edge.

import { MCP_PROTOCOL_VERSIONS, MCP_MAX_BODY_BYTES, validateArguments, handleMcpMessage, PARSE_ERROR, INVALID_REQUEST, INTERNAL_ERROR, rpcError } from '../research/core/mcp-rpc.mjs';

// The JSON-RPC core lives in research/mcp-rpc.mjs; these names stay importable from here.
export { MCP_PROTOCOL_VERSIONS, MCP_MAX_BODY_BYTES, validateArguments, handleMcpMessage };

/** `respond(message, request)` replaces the fixed `server` when each request needs its own reply logic (a per-request session). */
export function createMcpHttpHandler({ server, originAllowed, maxBodyBytes = MCP_MAX_BODY_BYTES, respond = message => handleMcpMessage(message, server) }) {
  return async function handle(request, send) {
    if (request.method !== 'POST') { send(405, rpcError(null, INVALID_REQUEST, 'use POST; this server has no SSE stream'), { allow: 'POST' }); return; }
    if (!originAllowed(request)) { send(403, rpcError(null, INVALID_REQUEST, 'origin not allowed')); return; }
    let text;
    try { text = await readBody(request, maxBodyBytes); }
    catch (error) {
      // Answer before closing: destroying the socket would hide the 413 from the client.
      send(error.status || 400, rpcError(null, INVALID_REQUEST, error.message), { connection: 'close' });
      return;
    }
    let message;
    try { message = JSON.parse(text); }
    catch { send(400, rpcError(null, PARSE_ERROR, 'invalid JSON')); return; }
    let reply;
    try { reply = await respond(message, request); }
    catch (error) { send(500, rpcError(message?.id, INTERNAL_ERROR, String(error?.message || error))); return; }
    if (reply === null) { send(202, null); return; }
    send(200, reply, reply.result?.protocolVersion ? { 'mcp-protocol-version': reply.result.protocolVersion } : {});
  };
}

function readBody(request, maxBytes) {
  return new Promise((resolve, reject) => {
    const chunks = []; let size = 0, overflow = false;
    request.on('data', (chunk) => {
      if (overflow) return; // drained, not buffered
      size += chunk.length;
      if (size > maxBytes) { overflow = true; chunks.length = 0; reject(Object.assign(new Error('body too large'), { status: 413 })); return; }
      chunks.push(chunk);
    });
    request.on('end', () => { if (!overflow) resolve(Buffer.concat(chunks).toString('utf8')); });
    request.on('error', reject);
  });
}
