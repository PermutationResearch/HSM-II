import { timingSafeEqual } from 'node:crypto';

function executorControlToken(env: NodeJS.ProcessEnv): string | undefined {
  const value = env['HSM_EXECUTOR_CONTROL_TOKEN']?.trim();
  return value || undefined;
}

export function executorControlAuthorized(
  authorization: string | undefined,
  env: NodeJS.ProcessEnv = process.env,
): boolean {
  const expected = executorControlToken(env);
  if (!expected || !authorization?.startsWith('Bearer ')) return false;
  const supplied = authorization.slice('Bearer '.length);
  const expectedBytes = Buffer.from(expected);
  const suppliedBytes = Buffer.from(supplied);
  return (
    expectedBytes.length === suppliedBytes.length &&
    timingSafeEqual(expectedBytes, suppliedBytes)
  );
}

export function routeRequiresExecutorControl(method: string, url: string): boolean {
  // Code-mode session routes spawn and drive a sandboxed host process, so they
  // are control-authorized on every verb (bead
  // hsm-nanocodex-governed-code-mode-b5l).
  if (
    url === '/code-mode/session' ||
    url.startsWith('/code-mode/session/') ||
    url === '/python/session' ||
    url.startsWith('/python/session/')
  ) {
    return true;
  }
  // Company OS integration calls carry their own tenant/execution identity,
  // but the host-to-sidecar channel still requires the dedicated bearer.
  if (method === 'POST' && url === '/mcp') return true;
  if (
    method === 'POST' &&
    (url === '/runs/register' || url === '/runs/revoke' || url === '/runs/close')
  ) {
    return true;
  }
  return (
    (method === 'POST' &&
      (url === '/execute' ||
        url === '/resume' ||
        url === '/shell/run' ||
        url === '/shell/session/close' ||
        url.startsWith('/elicit/respond/'))) ||
    (method === 'GET' && url === '/elicit/pending')
  );
}
