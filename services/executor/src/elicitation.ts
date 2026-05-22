/**
 * Elicitation state — tracks pending user-interaction requests and their responses.
 *
 * Two-phase model:
 *   1. On first execution: code calls tools.elicit() → ElicitationNeeded thrown
 *      → executor stores PendingElicitation, returns waiting_for_interaction
 *   2. User responds via POST /elicit/respond/:executionId
 *      → response stored in elicitResponses map
 *   3. Re-run: tools.elicit() calls POST /elicit/check → gets the stored response
 *      → execution continues normally
 */

import type { ElicitOptions, ElicitResult } from './runtime.js';
import type { ElicitationRequest, ElicitationResponse } from './types.js';

interface PendingElicitation {
  executionId: string;
  request: ElicitationRequest;
  storedAt: number;
}

// executionId → the elicitation request that was pending
const pendingElicitations = new Map<string, PendingElicitation>();

// executionId → the user's response
const elicitResponses = new Map<string, ElicitationResponse>();

const ELICITATION_TTL_MS = 60 * 60 * 1000; // 1 hour

/** Store that an elicitation is needed for this execution. */
export function storePendingElicitation(
  executionId: string,
  interaction: ElicitationRequest,
): void {
  pendingElicitations.set(executionId, {
    executionId,
    request: interaction,
    storedAt: Date.now(),
  });
}

/** Store the user's response so re-runs can pick it up. */
export function storeElicitResponse(
  executionId: string,
  response: ElicitationResponse,
): boolean {
  if (!pendingElicitations.has(executionId)) return false;
  elicitResponses.set(executionId, response);
  pendingElicitations.delete(executionId);
  return true;
}

/**
 * Check whether a response exists for this executionId.
 * Returns { status: "answered", response } or { status: "needs_response" }.
 * Called by the runtime's tools.elicit() implementation inside the sandbox.
 */
export function checkElicitResponse(executionId: string):
  | { status: 'answered'; response: ElicitResult }
  | { status: 'needs_response' } {
  const resp = elicitResponses.get(executionId);
  if (resp) {
    // Keep the response so repeated calls return the same value
    return {
      status: 'answered',
      response: { action: resp.action, content: resp.content },
    };
  }
  return { status: 'needs_response' };
}

export function getPendingElicitation(executionId: string): PendingElicitation | undefined {
  return pendingElicitations.get(executionId);
}

export function listPendingElicitations(): PendingElicitation[] {
  return Array.from(pendingElicitations.values());
}

/** Periodic cleanup of expired entries. */
export function sweepExpired(): void {
  const now = Date.now();
  for (const [id, entry] of pendingElicitations) {
    if (now - entry.storedAt > ELICITATION_TTL_MS) {
      pendingElicitations.delete(id);
      elicitResponses.delete(id);
    }
  }
}
