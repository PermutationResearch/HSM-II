/**
 * Source registry — manages MCP / OpenAPI / GraphQL / REST tool sources.
 *
 * Sources are loaded from ~/.hsm/executor-sources.json.
 * Each source exposes tools that are callable via tools.call() inside the sandbox.
 */

import { readFile, writeFile, mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { homedir } from 'node:os';
import type { ToolSource, ToolDescriptor } from './types.js';

const SOURCES_PATH = join(homedir(), '.hsm', 'executor-sources.json');

// In-memory cache
let sourcesCache: ToolSource[] | null = null;

async function responseJsonLimited(res: Response, maxBytes = 1_048_576): Promise<unknown> {
  if (!res.body) return {};
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let text = '';
  let bytes = 0;
  while (bytes < maxBytes) {
    const { done, value } = await reader.read();
    if (done) break;
    const take = value.subarray(0, Math.max(0, maxBytes - bytes));
    bytes += take.byteLength;
    text += decoder.decode(take, { stream: bytes < maxBytes });
    if (take.byteLength < value.byteLength) {
      await reader.cancel().catch(() => {});
      throw new Error(`response exceeds ${maxBytes} bytes`);
    }
  }
  text += decoder.decode();
  return text.trim() ? JSON.parse(text) : {};
}

export async function loadSources(): Promise<ToolSource[]> {
  if (sourcesCache !== null) return sourcesCache;
  try {
    const raw = await readFile(SOURCES_PATH, 'utf8');
    sourcesCache = (JSON.parse(raw) as ToolSource[]).filter((s) => s.enabled !== false);
    return sourcesCache;
  } catch {
    sourcesCache = getDefaultSources();
    return sourcesCache;
  }
}

export async function saveSources(sources: ToolSource[]): Promise<void> {
  await mkdir(join(homedir(), '.hsm'), { recursive: true });
  await writeFile(SOURCES_PATH, JSON.stringify(sources, null, 2), 'utf8');
  sourcesCache = sources.filter((s) => s.enabled !== false);
}

function getDefaultSources(): ToolSource[] {
  return [];
}

/**
 * Build a flat list of all tool descriptors across all enabled sources.
 * For MCP sources this inspects the server; for REST/OpenAPI sources it
 * parses the spec.  Falls back gracefully if a source is unreachable.
 */
export async function listAllTools(): Promise<ToolDescriptor[]> {
  const sources = await loadSources();
  const descriptors: ToolDescriptor[] = [];

  for (const source of sources) {
    try {
      const tools = await fetchToolsFromSource(source);
      descriptors.push(...tools);
    } catch (err) {
      // Don't let one bad source break the whole list
      console.error(`[executor/sources] error fetching tools from ${source.name}:`, err);
    }
  }

  return descriptors;
}

async function fetchToolsFromSource(source: ToolSource): Promise<ToolDescriptor[]> {
  switch (source.type) {
    case 'rest': {
      // Treat REST sources as single callable tool
      return [
        {
          name: source.name,
          source: source.name,
          description: source.description ?? `REST API at ${source.endpoint}`,
        },
      ];
    }
    case 'openapi': {
      return fetchOpenApiTools(source);
    }
    case 'mcp': {
      return fetchMcpTools(source);
    }
    case 'graphql': {
      return [
        {
          name: `${source.name}_query`,
          source: source.name,
          description: source.description ?? `GraphQL API at ${source.endpoint}`,
        },
      ];
    }
    default:
      return [];
  }
}

async function fetchOpenApiTools(source: ToolSource): Promise<ToolDescriptor[]> {
  const res = await fetch(source.endpoint, {
    headers: { Accept: 'application/json', ...(source.headers ?? {}) },
    signal: AbortSignal.timeout(5_000),
  });
  if (!res.ok) return [];

  const spec = (await responseJsonLimited(res)) as {
    paths?: Record<string, Record<string, { summary?: string; operationId?: string; requestBody?: unknown }>>;
  };

  const tools: ToolDescriptor[] = [];
  for (const [path, methods] of Object.entries(spec.paths ?? {})) {
    for (const [method, op] of Object.entries(methods)) {
      const name = op.operationId ?? `${source.name}_${method}_${path.replace(/\W/g, '_')}`;
      tools.push({
        name,
        source: source.name,
        description: op.summary ?? `${method.toUpperCase()} ${path}`,
      });
    }
  }
  return tools;
}

async function fetchMcpTools(source: ToolSource): Promise<ToolDescriptor[]> {
  try {
    const res = await fetch(`${source.endpoint}/tools/list`, {
      headers: { 'Content-Type': 'application/json', ...(source.headers ?? {}) },
      signal: AbortSignal.timeout(5_000),
    });
    if (!res.ok) return [];
    const data = (await responseJsonLimited(res)) as { tools?: Array<{ name: string; description?: string; inputSchema?: Record<string, unknown> }> };
    return (data.tools ?? []).map((t) => ({
      name: t.name,
      source: source.name,
      description: t.description ?? '',
      inputSchema: t.inputSchema,
    }));
  } catch {
    return [];
  }
}

/**
 * Search available tools by keyword (name or description).
 */
export async function searchTools(query: string): Promise<ToolDescriptor[]> {
  const q = query.toLowerCase();
  const all = await listAllTools();
  return all.filter(
    (t) => t.name.toLowerCase().includes(q) || t.description.toLowerCase().includes(q),
  );
}

/**
 * Get full descriptor for a single named tool.
 */
export async function describeTool(name: string): Promise<ToolDescriptor | undefined> {
  const all = await listAllTools();
  return all.find((t) => t.name === name);
}

/**
 * Call a tool by name with parameters.
 * Routes to the appropriate source based on the tool registry.
 */
export async function callTool(toolName: string, params: unknown): Promise<unknown> {
  const all = await listAllTools();
  const descriptor = all.find((t) => t.name === toolName);
  if (!descriptor) throw new Error(`Tool not found: ${toolName}`);

  const sources = await loadSources();
  const source = sources.find((s) => s.name === descriptor.source);
  if (!source) throw new Error(`Source not found: ${descriptor.source}`);

  return callToolOnSource(source, toolName, params);
}

async function callToolOnSource(
  source: ToolSource,
  toolName: string,
  params: unknown,
): Promise<unknown> {
  switch (source.type) {
    case 'mcp': {
      const res = await fetch(`${source.endpoint}/tools/call`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', ...(source.headers ?? {}) },
        body: JSON.stringify({ name: toolName, arguments: params }),
        signal: AbortSignal.timeout(30_000),
      });
      if (!res.ok) throw new Error(`MCP call failed: ${res.status}`);
      return responseJsonLimited(res);
    }
    case 'rest': {
      const res = await fetch(source.endpoint, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', ...(source.headers ?? {}) },
        body: JSON.stringify({ tool: toolName, params }),
        signal: AbortSignal.timeout(30_000),
      });
      if (!res.ok) throw new Error(`REST call failed: ${res.status}`);
      return responseJsonLimited(res);
    }
    default:
      throw new Error(`Unsupported source type: ${source.type}`);
  }
}
