import path from "path";
import { fileURLToPath } from "url";

// Absolute app root so Turbopack does not walk up to e.g. ~/package-lock.json
const __dirname = path.dirname(fileURLToPath(import.meta.url));
// When running inside a git worktree the node_modules symlink resolves to the
// parent repo.  Widen Turbopack's root to the monorepo root so it can follow
// the symlink without hitting a "points out of filesystem root" panic.
const turbopackRoot = path.resolve(__dirname, "../../../../../");

/** @type {import('next').NextConfig} */
const nextConfig = {
  reactStrictMode: true,
  output: "standalone",
  turbopack: {
    root: turbopackRoot,
  },
  // `/api/company/*` and `/api/console/*` are proxied by App Route handlers (see app/api/company, app/api/console).
};

export default nextConfig;
