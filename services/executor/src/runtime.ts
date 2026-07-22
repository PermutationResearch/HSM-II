/**
 * tools.* API — injected as a global into every executor sandbox.
 *
 * This module is imported by the auto-generated preamble prepended to every
 * piece of user code.  It makes HTTP calls back to the running executor
 * service so the sandboxed code never needs credentials or service URLs.
 */

export interface ToolsConfig {
  executorBaseUrl: string;
  executionId: string;
  evidenceToken: string;
}

export interface SearchResult {
  name: string;
  source: string;
  description: string;
}

export interface ToolDescriptor {
  name: string;
  source: string;
  description: string;
  inputSchema?: Record<string, unknown>;
}

export interface SourceInfo {
  name: string;
  type: string;
  description?: string;
  enabled: boolean;
}

export interface ElicitOptions {
  mode?: 'confirm' | 'form' | 'url';
  message: string;
  url?: string;
  schema?: Record<string, unknown>;
}

export interface ElicitResult {
  action: 'accept' | 'decline' | 'cancel';
  content?: unknown;
}

async function responseTextLimited(res: Response, maxBytes = 65_536): Promise<string> {
  if (!res.body) return '';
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
      text += '\n[truncated]';
      await reader.cancel().catch(() => {});
      break;
    }
  }
  return text + decoder.decode();
}

/**
 * Thrown inside the sandbox when elicitation is needed for the first time.
 * The sandbox runner catches this and stores the execution for re-run.
 */
export class ElicitationNeeded extends Error {
  constructor(
    public readonly executionId: string,
    public readonly request: ElicitOptions,
  ) {
    super(`elicitation_needed:${executionId}`);
    this.name = 'ElicitationNeeded';
  }
}

async function apiFetch(url: string, init?: RequestInit): Promise<unknown> {
  const res = await fetch(url, init);
  if (!res.ok) {
    const text = await responseTextLimited(res).catch(() => '');
    throw new Error(`executor API ${url} → ${res.status}: ${text}`);
  }
  return res.json();
}

export function createTools(config: ToolsConfig) {
  const { executorBaseUrl: base, executionId, evidenceToken } = config;
  const terminateExecution = process.exit.bind(process);

  return {
    /**
     * Search available tools by keyword.
     * Returns top matching tool names and descriptions.
     */
    search: async (query: string): Promise<SearchResult[]> => {
      return apiFetch(
        `${base}/tools/search?q=${encodeURIComponent(query)}&executionId=${executionId}&evidenceToken=${encodeURIComponent(evidenceToken)}`,
      ) as Promise<SearchResult[]>;
    },

    describe: {
      /**
       * Get the full schema and description for a named tool.
       */
      tool: async (name: string): Promise<ToolDescriptor> => {
        return apiFetch(
          `${base}/tools/describe/${encodeURIComponent(name)}?executionId=${executionId}&evidenceToken=${encodeURIComponent(evidenceToken)}`,
        ) as Promise<ToolDescriptor>;
      },
    },

    /**
     * Call a tool by name with the given parameters.
     */
    call: async (toolName: string, params: unknown): Promise<unknown> => {
      return apiFetch(`${base}/tools/call`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ tool: toolName, params, executionId, evidenceToken }),
      });
    },

    /** Record the final operator-facing summary and stop this execution. */
    done: async (summary: string): Promise<never> => {
      await apiFetch(`${base}/tools/done`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ executionId, evidenceToken, summary }),
      });
      terminateExecution(0);
      throw new Error('executor termination returned unexpectedly');
    },

    executor: {
      sources: {
        /**
         * List all configured API sources (MCP / OpenAPI / GraphQL / REST).
         */
        list: async (): Promise<SourceInfo[]> => {
          return apiFetch(`${base}/sources?executionId=${executionId}&evidenceToken=${encodeURIComponent(evidenceToken)}`) as Promise<SourceInfo[]>;
        },
      },
    },

    /**
     * Request user interaction.
     *
     * On the FIRST call for a given executionId this throws ElicitationNeeded,
     * which the sandbox runner catches to pause execution.
     *
     * On RE-RUN (after the user has responded) this returns the stored response
     * immediately without throwing.
     */
    elicit: async (opts: ElicitOptions): Promise<ElicitResult> => {
      const res = await apiFetch(`${base}/elicit/check`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ executionId, evidenceToken, ...opts }),
      }) as { status: 'answered'; response: ElicitResult } | { status: 'needs_response' };

      if (res.status === 'answered') {
        return res.response;
      }

      // No answer yet — throw to pause the execution
      throw new ElicitationNeeded(executionId, opts);
    },
  };
}
