// What a workspace process says when something goes wrong outside a request (2026-11-18). Until then it had no
// handlers: one stray rejected promise in background work ended the process and every answer in flight, with an
// undated stack as the only trace. A rejection is now recorded and the workspace keeps serving. An uncaught exception
// is recorded, running answers are stopped the way a restart stops them, and the process exits 1, because the state
// after one is unknown. Every line is dated, names the code it ran and passes through `redact` (the workspace token).
export function recordCrashes({ proc = process, write = line => console.error(line), redact = text => text, version = '', stop = async () => {}, stopWithinMs = 6000 } = {}) {
  const line = (kind, error) => { try { write(redact(`${new Date().toISOString()} ${kind}${version ? ` (${version})` : ''}: ${error?.stack ?? error}`)); } catch { /* the record is lost, the handling is not */ } };
  proc.on('unhandledRejection', error => line('unhandled rejection, still serving', error));
  proc.on('uncaughtException', error => {
    line('uncaught exception, stopping', error);
    setTimeout(() => proc.exit(1), stopWithinMs).unref?.();
    Promise.resolve().then(stop).catch(() => {}).finally(() => proc.exit(1));
  });
}
