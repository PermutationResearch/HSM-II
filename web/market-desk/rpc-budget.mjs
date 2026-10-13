// A delayed HTTP budget slot must not keep a stopped producer alive.
export function waitForRpcBudget(milliseconds, signal) {
  const stopped = () => new Error('RPC stopped during shutdown');
  if (signal?.aborted) return Promise.reject(stopped());
  return new Promise((resolve, reject) => {
    const abort = () => { clearTimeout(timer); reject(stopped()); };
    const timer = setTimeout(() => {
      signal?.removeEventListener('abort', abort);
      resolve();
    }, Math.max(0, milliseconds));
    signal?.addEventListener('abort', abort, { once: true });
  });
}
