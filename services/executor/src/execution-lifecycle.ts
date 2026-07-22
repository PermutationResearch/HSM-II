import type { ExecuteResult } from './types.js';

/**
 * A successful snippet is not necessarily the end of a multi-step RLM run.
 * Only a host-recorded terminal receipt lets the executor release scoped
 * credentials; otherwise the lifecycle owner or TTL sweep performs cleanup.
 */
export function shouldRemoveExecutionSourcesAfterResult(result: ExecuteResult): boolean {
  return result.status === 'success' && result.terminal !== undefined;
}
