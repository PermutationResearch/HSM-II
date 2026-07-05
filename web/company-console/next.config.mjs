import fs from "fs";
import path from "path";
import { fileURLToPath } from "url";

// Absolute app root so Turbopack does not walk up to e.g. ~/package-lock.json
const __dirname = path.dirname(fileURLToPath(import.meta.url));

/**
 * Next only auto-loads `.env*` inside `web/company-console/`. Many devs keep
 * `OPENROUTER_API_KEY` in the monorepo root — merge those into `process.env` so
 * App Routes can stream operator chat without duplicating secrets.
 */
function mergeOpenRouterFromRepoRootDotenv() {
  const candidates = [
    path.join(__dirname, "..", "..", ".env"),
    path.join(__dirname, "..", "..", ".env.local"),
  ];
  for (const fp of candidates) {
    let text;
    try {
      text = fs.readFileSync(fp, "utf8");
    } catch {
      continue;
    }
    for (const line of text.split(/\r?\n/)) {
      const t = line.trim();
      if (!t || t.startsWith("#")) continue;
      const m = /^(OPENROUTER_API_KEY|OPENROUTER_API_BASE|HSM_OPENROUTER_API_KEY)\s*=\s*(.*)$/.exec(t);
      if (!m) continue;
      let val = m[2].trim();
      if (
        (val.startsWith('"') && val.endsWith('"')) ||
        (val.startsWith("'") && val.endsWith("'"))
      ) {
        val = val.slice(1, -1);
      }
      const keyName = m[1];
      if (keyName === "HSM_OPENROUTER_API_KEY") {
        if (!process.env.OPENROUTER_API_KEY) process.env.OPENROUTER_API_KEY = val;
      } else if (!process.env[keyName]) {
        process.env[keyName] = val;
      }
    }
  }
}

mergeOpenRouterFromRepoRootDotenv();

function strictSecurityEnabledFromEnv() {
  const raw = (process.env.HSM_STRICT_SECURITY_MODE ?? "").trim().toLowerCase();
  return raw === "1" || raw === "true" || raw === "yes" || raw === "on";
}

function strictExternalRateLimitStoreConfigured() {
  const upstashUrl = (process.env.UPSTASH_REDIS_REST_URL ?? "").trim();
  const upstashToken = (process.env.UPSTASH_REDIS_REST_TOKEN ?? "").trim();
  const explicitStore = (process.env.HSM_STRICT_RATE_LIMIT_STORE ?? "").trim().toLowerCase();

  return Boolean(
    (upstashUrl && upstashToken) ||
      (explicitStore === "upstash" && upstashUrl && upstashToken)
  );
}

function warnIfStrictSecurityUsesInMemoryRateLimit() {
  if (!strictSecurityEnabledFromEnv()) return;
  if (strictExternalRateLimitStoreConfigured()) return;
  console.warn(
    "[company-console] HSM_STRICT_SECURITY_MODE is enabled, but no external shared rate-limit store is configured. " +
      "The current limiter is in-process only and does not protect multi-replica deployments. " +
      "For production, back strict rate limiting with Redis or Upstash and move enforcement to shared storage."
  );
}

warnIfStrictSecurityUsesInMemoryRateLimit();

const securityHeaders = [
  { key: "X-Content-Type-Options", value: "nosniff" },
  { key: "X-Frame-Options", value: "DENY" },
  { key: "X-XSS-Protection", value: "1; mode=block" },
  { key: "Referrer-Policy", value: "strict-origin-when-cross-origin" },
  { key: "Permissions-Policy", value: "camera=(), microphone=(self), geolocation=()" },
];

const beadsViewerFrameHeaders = [
  ...securityHeaders.filter((header) => header.key !== "X-Frame-Options"),
  { key: "X-Frame-Options", value: "SAMEORIGIN" },
];

/** @type {import('next').NextConfig} */
const nextConfig = {
  env: {
    NEXT_PUBLIC_HSM_COMPANY_CONSOLE_PORT:
      process.env.NEXT_PUBLIC_HSM_COMPANY_CONSOLE_PORT ??
      process.env.HSM_COMPANY_CONSOLE_PORT ??
      "3050",
    NEXT_PUBLIC_COMPANY_CONSOLE_ORIGIN:
      process.env.NEXT_PUBLIC_COMPANY_CONSOLE_ORIGIN ??
      `http://127.0.0.1:${process.env.HSM_COMPANY_CONSOLE_PORT ?? "3050"}`,
  },
  reactStrictMode: true,
  output: "standalone",
  allowedDevOrigins: ["127.0.0.1", "localhost"],
  turbopack: {
    root: __dirname,
  },
  webpack(config) {
    config.experiments = {
      ...config.experiments,
      asyncWebAssembly: true,
    };
    return config;
  },
  // `/api/company/*` and `/api/console/*` are proxied by App Route handlers (see app/api/company, app/api/console).
  async headers() {
    return [
      {
        source: "/api/beads-viewer",
        headers: beadsViewerFrameHeaders,
      },
      {
        source: "/((?!api/beads-viewer).*)",
        headers: securityHeaders,
      },
    ];
  },
};

export default nextConfig;
