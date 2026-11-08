// Read-only MCP endpoint (Streamable HTTP, stateless JSON responses).
//
// One POST carries one JSON-RPC message. The server answers `initialize`,
// `ping`, `tools/list` and `tools/call`; notifications get 202 with no body.
// There are no sessions, no server-initiated messages and no SSE stream, so
// GET is 405. Every tool is read-only public data (see agent-tools.mjs).
//
// Pure where it matters: `handleMcpMessage` maps a parsed message to a reply
// and is what the tests drive; `createMcpHttpHandler` is the thin HTTP edge.

export const MCP_PROTOCOL_VERSIONS = Object.freeze(['2025-11-25', '2025-06-18', '2025-03-26']);
export const MCP_MAX_BODY_BYTES = 65_536;

const PARSE_ERROR = -32700, INVALID_REQUEST = -32600, METHOD_NOT_FOUND = -32601, INVALID_PARAMS = -32602, INTERNAL_ERROR = -32603;

const rpcError = (id, code, message) => ({ jsonrpc: '2.0', id: id ?? null, error: { code, message } });
const rpcResult = (id, result) => ({ jsonrpc: '2.0', id, result });

/**
 * Checks `args` against the small JSON Schema subset the tool catalogue uses:
 * object/properties/required/additionalProperties:false, string (enum, pattern,
 * maxLength), number/integer (minimum, maximum), boolean, array of strings
 * (maxItems, items.pattern). Returns an error message or null.
 */
export function validateArguments(schema, args) {
  if (args === undefined) args = {};
  if (!args || typeof args !== 'object' || Array.isArray(args)) return 'arguments must be an object';
  const properties = schema.properties || {};
  for (const name of schema.required || []) if (args[name] === undefined) return `missing required argument "${name}"`;
  for (const [name, value] of Object.entries(args)) {
    const rule = properties[name];
    if (!rule) { if (schema.additionalProperties === false) return `unknown argument "${name}"`; continue; }
    const problem = checkValue(rule, value);
    if (problem) return `argument "${name}" ${problem}`;
  }
  return null;
}

function checkValue(rule, value) {
  switch (rule.type) {
    case 'string':
      if (typeof value !== 'string') return 'must be a string';
      if (rule.enum && !rule.enum.includes(value)) return `must be one of ${rule.enum.join(', ')}`;
      if (rule.maxLength !== undefined && value.length > rule.maxLength) return `must be at most ${rule.maxLength} characters`;
      if (rule.pattern && !new RegExp(rule.pattern).test(value)) return `must match ${rule.pattern}`;
      return null;
    case 'integer':
    case 'number':
      if (typeof value !== 'number' || !Number.isFinite(value)) return 'must be a number';
      if (rule.type === 'integer' && !Number.isInteger(value)) return 'must be an integer';
      if (rule.minimum !== undefined && value < rule.minimum) return `must be at least ${rule.minimum}`;
      if (rule.maximum !== undefined && value > rule.maximum) return `must be at most ${rule.maximum}`;
      return null;
    case 'boolean':
      return typeof value === 'boolean' ? null : 'must be a boolean';
    case 'array':
      if (!Array.isArray(value)) return 'must be an array';
      if (rule.minItems !== undefined && value.length < rule.minItems) return `must have at least ${rule.minItems} items`;
      if (rule.maxItems !== undefined && value.length > rule.maxItems) return `must have at most ${rule.maxItems} items`;
      for (const item of value) { const problem = checkValue(rule.items || {}, item); if (problem) return `item ${problem}`; }
      return null;
    default:
      return null;
  }
}

/**
 * @param {unknown} message parsed JSON-RPC message
 * @param {{ tools: Array<{name:string, title?:string, description:string, inputSchema:object, handler:(args:object)=>unknown}>,
 *   serverInfo: {name:string, version:string}, instructions?: string }} server
 * @returns {Promise<object|null>} the reply, or null for a notification
 */
export async function handleMcpMessage(message, { tools, serverInfo, instructions, resources = [] }) {
  if (Array.isArray(message)) return rpcError(null, INVALID_REQUEST, 'batched requests are not supported');
  if (!message || typeof message !== 'object' || message.jsonrpc !== '2.0' || typeof message.method !== 'string') {
    return rpcError(message?.id, INVALID_REQUEST, 'expected a JSON-RPC 2.0 request');
  }
  const { id, method, params } = message;
  if (id === undefined) return null; // notification (initialized, cancelled, ...)
  switch (method) {
    case 'initialize': {
      const requested = params?.protocolVersion;
      const protocolVersion = MCP_PROTOCOL_VERSIONS.includes(requested) ? requested : MCP_PROTOCOL_VERSIONS[0];
      return rpcResult(id, { protocolVersion, capabilities: { tools: { listChanged: false }, ...(resources.length ? { resources: { listChanged: false, subscribe: false } } : {}) }, serverInfo, ...(instructions ? { instructions } : {}) });
    }
    case 'ping':
      return rpcResult(id, {});
    case 'tools/list':
      return rpcResult(id, {
        tools: tools.map(({ name, title, description, inputSchema, annotations, _meta }) => ({
          name, ...(title ? { title } : {}), description, inputSchema,
          annotations: annotations ?? { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
          ...(_meta ? { _meta } : {}),
        })),
      });
    case 'resources/list':
      return resources.length ? rpcResult(id, { resources: resources.map(({uri,name,description,mimeType})=>({uri,name,description,mimeType})) }) : rpcError(id, METHOD_NOT_FOUND, `method not found: ${message.method}`);
    case 'resources/read': {
      if (!resources.length) return rpcError(id, METHOD_NOT_FOUND, `method not found: ${message.method}`);
      const resource=resources.find(item=>item.uri===params?.uri);
      if (!resource) return rpcError(id, INVALID_PARAMS, 'unknown resource');
      return rpcResult(id,{contents:[{uri:resource.uri,mimeType:resource.mimeType,text:await resource.read(),...(resource._meta?{_meta:resource._meta}:{})}]});
    }
    case 'tools/call': {
      const tool = tools.find((candidate) => candidate.name === params?.name);
      if (!tool) return rpcError(id, INVALID_PARAMS, `unknown tool "${params?.name}"`);
      const problem = validateArguments(tool.inputSchema, params.arguments);
      if (problem) return rpcError(id, INVALID_PARAMS, problem);
      try {
        const value = await tool.handler(params.arguments || {});
        const structured = value && typeof value === 'object' && !Array.isArray(value) ? value : { result: value };
        return rpcResult(id, { content: [{ type: 'text', text: JSON.stringify(structured) }], structuredContent: structured, isError: false });
      } catch (error) {
        // A tool that could not produce its data reports it as a tool error the model can read.
        return rpcResult(id, { content: [{ type: 'text', text: `${tool.name} failed: ${error?.message || error}` }], isError: true });
      }
    }
    default:
      return rpcError(id, METHOD_NOT_FOUND, `method not found: ${method}`);
  }
}

/**
 * HTTP edge for /mcp. `handle(request, send)` reads the body and replies through
 * `send(status, body|null, headers)`; `originAllowed(request)` enforces the
 * DNS-rebinding rule for browser callers.
 */
export function createMcpHttpHandler({ server, originAllowed, maxBodyBytes = MCP_MAX_BODY_BYTES }) {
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
    try { reply = await handleMcpMessage(message, server); }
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
