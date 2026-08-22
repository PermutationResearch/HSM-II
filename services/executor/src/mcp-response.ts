export interface ExecutorToolResultPayload {
  status?: string;
  executionId: string;
  output?: string;
  error?: string;
  interaction?: unknown;
  toolResults?: Array<{ tool: string; source: string; success: boolean }>;
  sandbox?: unknown;
  terminal?: unknown;
}

export async function parseExecutorHttpResponse(
  res: Response,
  maxBytes = 1_048_576,
): Promise<unknown> {
  let payload: unknown = {};
  if (res.body) {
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
        throw new Error(`executor response exceeds ${maxBytes} bytes`);
      }
    }
    text += decoder.decode();
    payload = text.trim() ? JSON.parse(text) : {};
  }
  if (!res.ok) {
    const detail = typeof payload === 'object' && payload !== null
      ? (payload as { error?: unknown }).error
      : undefined;
    const message = typeof detail === 'string' && detail.trim()
      ? detail.trim().slice(0, 1_000)
      : 'request failed';
    throw new Error(`executor HTTP ${res.status}: ${message}`);
  }
  return payload;
}

export function formatExecutorToolResult(
  result: ExecutorToolResultPayload,
): { text: string; isError: boolean } {
  if (result.status === 'success') {
    return { text: result.output ?? '(no output)', isError: false };
  }
  if (result.status === 'waiting_for_interaction') {
    return {
      text: JSON.stringify({
        status: 'waiting_for_interaction',
        executionId: result.executionId,
        interaction: result.interaction,
      }),
      isError: false,
    };
  }
  if (result.status === 'error') {
    return { text: `Error: ${result.error ?? 'unknown'}`, isError: true };
  }
  return { text: 'Error: malformed executor response', isError: true };
}
