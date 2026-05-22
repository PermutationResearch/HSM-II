import { startServer } from './server.js';
import { registerSidecar, unregisterSidecar } from './registry.js';

const PORT = parseInt(process.env['HSM_EXECUTOR_PORT'] ?? '3849', 10);
const HOST = process.env['HSM_EXECUTOR_HOST'] ?? '127.0.0.1';
const CWD = process.env['HSM_EXECUTOR_CWD'] ?? process.cwd();

const server = startServer();

// Register in per-workspace sidecar registry
registerSidecar({
  cwd: CWD,
  port: PORT,
  baseUrl: `http://${HOST}:${PORT}`,
  pid: process.pid,
  startedAt: new Date().toISOString(),
}).catch((err) => {
  console.error('[executor] failed to register sidecar:', err);
});

// Cleanup on exit
const cleanup = async () => {
  server.close();
  await unregisterSidecar(CWD, process.pid).catch(() => {});
  process.exit(0);
};

process.on('SIGTERM', cleanup);
process.on('SIGINT', cleanup);
