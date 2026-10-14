import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { InMemoryTransport } from '@modelcontextprotocol/sdk/inMemory.js';
import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js';
import { registerAppResource, registerAppTool, RESOURCE_MIME_TYPE } from '@modelcontextprotocol/ext-apps/server';
import { OpenAIExtensions } from '@openai/mcp-extensions/server';
import { createCompanyOsMcpServer } from '../../../services/company-os-mcp-server/src/tool-definitions.ts';
export { CompanyOsMcpClient } from '../../../services/company-os-mcp-server/src/client.ts';
import { defaultCliAuth, resolveCliClient } from '../../../services/company-os-mcp-server/src/cli-client.ts';

export const READ_TOOLS = [
  'company_os_health', 'company_os_get_company', 'company_os_list_tasks',
  'company_os_get_task', 'company_os_list_agent_runs', 'company_os_run_story',
  'company_os_search_memory', 'company_os_list_approvals', 'company_os_show_approval',
  'company_os_verify_task', 'company_os_verify_run',
];
const URI = 'ui://company-os/work-and-evidence';
const ICON = 'data:image/svg+xml,' + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.33"><rect x="3" y="3" width="14" height="14" rx="3"/><path d="M6 7h8M6 10h5M6 13h8"/></svg>');

export async function createPlugin({ client, html } = {}) {
  client ??= await resolveCliClient(defaultCliAuth(false));
  const companyId = client.defaultCompanyId;
  if (!companyId || client.principalCompanyId !== companyId) {
    throw new Error('Company OS plugin requires a matching scoped company session. Run company-os login.');
  }
  const runtime = createCompanyOsMcpServer({ client, toolScope: new Set(READ_TOOLS), loadAuthFiles: false, reloadAuth: async () => {} });
  const upstream = new Client({ name: 'company-os-plugin', version: '0.1.0' });
  const [serverTransport, clientTransport] = InMemoryTransport.createLinkedPair();
  await runtime.server.connect(serverTransport);
  await upstream.connect(clientTransport);
  const server = new McpServer({ name: 'company-os-plugin', version: '0.1.0' }, {
    instructions: 'Company OS is authoritative for company work. Read tools use the connected company only. Inspect and verify evidence before claiming completion. This plugin cannot authorize mutations.',
  });
  new OpenAIExtensions(server);
  async function call(name, args = {}) {
    if (args.company_id && args.company_id !== companyId) {
      return { isError: true, content: [{ type: 'text', text: 'Cross-company access refused.' }] };
    }
    return upstream.callTool({ name, arguments: { ...args, company_id: companyId } });
  }
  for (const name of READ_TOOLS) {
    const definition = runtime.toolDefinitions.get(name);
    if (!definition || definition.authority !== 'read_only') throw new Error(`Missing read-only tool: ${name}`);
    server.registerTool(name, {
      description: definition.description,
      inputSchema: definition.inputSchema,
      annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: true },
    }, args => call(name, args));
  }
  html ??= await readFile(new URL('./app.html', import.meta.url), 'utf8');
  registerAppResource(server, 'work-and-evidence', URI, {}, async () => ({ contents: [{
    uri: URI, mimeType: RESOURCE_MIME_TYPE, text: html,
    _meta: { ui: { csp: { connectDomains: [], resourceDomains: [] } }, 'openai/ui': {
      preferredDisplayMode: 'fullscreen', availableDisplayModes: ['inline', 'fullscreen'],
    } },
  }] }));
  for (const [name, title, type] of [
    ['company_os_overview', 'Company OS', 'global'],
    ['company_os_work_evidence', 'Work & Evidence', 'thread'],
  ]) {
    registerAppTool(server, name, {
      title, icons: [{ src: ICON, mimeType: 'image/svg+xml', sizes: ['any'] }], description: 'Open the connected company’s tasks, pending approvals, and recent runs. Read-only; lists are bounded to 20 items.',
      inputSchema: {}, annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: true },
      _meta: { ui: { resourceUri: URI }, 'openai/ui': { entrypoints: [{ type }] } },
    }, async () => {
      const sections = {};
      for (const [key, tool, args] of [
        ['tasks', 'company_os_list_tasks', { limit: 20 }],
        ['approvals', 'company_os_list_approvals', { status: 'pending', limit: 20 }],
        ['runs', 'company_os_list_agent_runs', { limit: 20 }],
      ]) sections[key] = await call(tool, args);
      return { content: [{ type: 'text', text: 'Company OS work and evidence. Each section reports its own outcome; lists show at most 20 items.' }], structuredContent: { company_id: companyId, sections } };
    });
  }
  return { server, close: async () => { await server.close(); await upstream.close(); await runtime.server.close(); } };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    const plugin = await createPlugin();
    await plugin.server.connect(new StdioServerTransport());
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
