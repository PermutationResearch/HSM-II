/**
 * Mirror harness CompletionEvents into Company OS execution log (google/ax-style seq).
 *
 * Set `HSM_COMPANY_OS_URL` (e.g. http://127.0.0.1:3847) to enable. Failures are logged
 * and do not block the harness stream.
 */

import type { CompletionEvent } from './types.js';

function companyOsBase(): string | null {
  const u = process.env['HSM_COMPANY_OS_URL']?.trim();
  return u && u.length > 0 ? u.replace(/\/$/, '') : null;
}

export function mirrorExecutionEvent(taskId: string, event: CompletionEvent): void {
  const base = companyOsBase();
  if (!base || !taskId.trim()) return;

  const url = `${base}/api/company/tasks/${encodeURIComponent(taskId)}/execution-events`;
  const body = JSON.stringify({
    event_type: event.event_type,
    actor: 'claude-harness',
    payload: event,
  });

  fetch(url, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body,
  }).catch((err) => {
    console.warn('[execution-events] append failed:', String(err));
  });
}
