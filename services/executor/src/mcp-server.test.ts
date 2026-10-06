import assert from 'node:assert/strict';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StdioClientTransport } from '@modelcontextprotocol/sdk/client/stdio.js';

test('model-facing executor MCP exposes code only and no approval continuation', {
  timeout: 10_000,
}, async () => {
  const transport = new StdioClientTransport({
    command: process.execPath,
    args: ['--import', 'tsx', fileURLToPath(new URL('./mcp-server.ts', import.meta.url))],
    env: {
      ...process.env,
      HSM_EXECUTOR_URL: 'http://127.0.0.1:1',
      HSM_EXECUTOR_RUN_TOKEN: 'a'.repeat(64),
      HSM_EXECUTOR_CONTROL_TOKEN: '',
    },
  });
  const client = new Client({ name: 'boundary-test', version: '1.0.0' });
  try {
    await client.connect(transport);
    const tools = await client.listTools();
    assert.deepEqual(tools.tools.map((tool) => tool.name), ['execute']);
    assert.deepEqual(Object.keys(tools.tools[0]!.inputSchema.properties ?? {}), ['code']);
  } finally {
    await client.close();
  }
});
