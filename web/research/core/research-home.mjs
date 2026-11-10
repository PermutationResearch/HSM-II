// The research desk's one state directory (2026-11-08): RESEARCH_HOME, then the market desk's MARKET_DESK_HOME (the
// same folder today), then ~/.market-desk. Everything the desk writes (chats, cards, series, watches, ideas, pins,
// jobs, exports, published dashboards) goes under it, owner-only.
import { chmodSync, mkdirSync, statSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';

export function researchHome(env = process.env) {
  return resolve(env.RESEARCH_HOME || env.MARKET_DESK_HOME || join(homedir(), '.market-desk'));
}

/** Create the home if missing and make it owner-only (0700); returns the path. */
export function ensureHome(home = researchHome()) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  if ((statSync(home).mode & 0o077) !== 0) chmodSync(home, 0o700);
  return home;
}
