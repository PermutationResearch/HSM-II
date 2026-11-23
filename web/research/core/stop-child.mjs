/** Stop a provider child: SIGTERM, then SIGKILL if it is still running after the grace period. A CLI that ignores or
 * is slow to honor SIGTERM must not hold its pipes, and with them the workspace's shutdown, open. */
export const KILL_GRACE_MS = 1000;
export function stopChild(child, graceMs = KILL_GRACE_MS) {
  const running = () => child.exitCode === null && child.signalCode === null;
  if (!running()) return;
  child.kill();
  setTimeout(() => { if (running()) child.kill('SIGKILL'); }, graceMs).unref();
}
