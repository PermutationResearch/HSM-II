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
import type {
  ElicitAction,
  ElicitationRequest,
  ElicitationResponse,
} from './types.js';

interface PendingElicitation {
  executionId: string;
  request: ElicitationRequest;
  storedAt: number;
}

// executionId → the elicitation request that was pending
const pendingElicitations = new Map<string, PendingElicitation>();

interface StoredElicitationResponse {
  response: ElicitationResponse;
  storedAt: number;
}

// executionId → the user's response
const elicitResponses = new Map<string, StoredElicitationResponse>();

export const ELICITATION_TTL_MS = 60 * 60 * 1000; // 1 hour

export function isElicitAction(value: unknown): value is ElicitAction {
  return value === 'accept' || value === 'decline' || value === 'cancel';
}

/** Store that an elicitation is needed for this execution. */
export function storePendingElicitation(
  executionId: string,
  interaction: ElicitationRequest,
): void {
  // A rerun may consume one answer and then pause on a later elicitation. The
  // new pending request supersedes the consumed answer for this execution.
  elicitResponses.delete(executionId);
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
  elicitResponses.set(executionId, { response, storedAt: Date.now() });
  pendingElicitations.delete(executionId);
  return true;
}

export function prepareElicitResume(
  executionId: string,
  response: ElicitationResponse,
): boolean {
  if (storeElicitResponse(executionId, response)) return true;
  return elicitResponses.has(executionId);
}

export function clearElicitationState(executionId: string): void {
  pendingElicitations.delete(executionId);
  elicitResponses.delete(executionId);
}

/**
 * Check whether a response exists for this executionId.
 * Returns { status: "answered", response } or { status: "needs_response" }.
 * Called by the runtime's tools.elicit() implementation inside the sandbox.
 */
export function checkElicitResponse(executionId: string):
  | { status: 'answered'; response: ElicitResult }
  | { status: 'needs_response' } {
  const stored = elicitResponses.get(executionId);
  if (stored) {
    // Keep the response so repeated calls return the same value
    return {
      status: 'answered',
      response: {
        action: stored.response.action,
        content: stored.response.content,
      },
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
export function sweepExpired(now = Date.now()): string[] {
  const expired = new Set<string>();
  for (const [id, entry] of pendingElicitations) {
    if (now - entry.storedAt > ELICITATION_TTL_MS) {
      pendingElicitations.delete(id);
      elicitResponses.delete(id);
      expired.add(id);
    }
  }
  for (const [id, entry] of elicitResponses) {
    if (now - entry.storedAt > ELICITATION_TTL_MS) {
      elicitResponses.delete(id);
      expired.add(id);
    }
  }
  return Array.from(expired);
}
