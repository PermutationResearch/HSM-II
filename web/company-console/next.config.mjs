import path from "path";
import { fileURLToPath } from "url";

// Absolute app root so Turbopack does not walk up to e.g. ~/package-lock.json
const __dirname = path.dirname(fileURLToPath(import.meta.url));

// Provider credentials belong to the authenticated Company OS runtime/API.
// Next startup may read routing and origin settings, but must not merge a
// repository dotenv file or expose a provider key to App Routes/browser code.

function strictSecurityEnabledFromEnv() {
  const raw = (process.env.HSM_STRICT_SECURITY_MODE ?? "").trim().toLowerCase();
  return raw === "1" || raw === "true" || raw === "yes" || raw === "on";
}

function strictExternalRateLimitStoreConfigured() {
  const upstashUrl = (process.env.UPSTASH_REDIS_REST_URL ?? "").trim();
  const upstashToken = (process.env.UPSTASH_REDIS_REST_TOKEN ?? "").trim();
  const explicitStore = (process.env.HSM_STRICT_RATE_LIMIT_STORE ?? "").trim().toLowerCase();

  return Boolean(
    (upstashUrl && upstashToken) || (explicitStore === "upstash" && upstashUrl && upstashToken),
  );
}

function warnIfStrictSecurityUsesInMemoryRateLimit() {
  if (!strictSecurityEnabledFromEnv()) return;
  if (strictExternalRateLimitStoreConfigured()) return;
  console.warn(
    "[company-console] HSM_STRICT_SECURITY_MODE is enabled, but no external shared rate-limit store is configured. " +
      "The current limiter is in-process only and does not protect multi-replica deployments. " +
      "For production, back strict rate limiting with Redis or Upstash and move enforcement to shared storage.",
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

const openvidHeaders = securityHeaders.map((header) =>
  header.key === "Permissions-Policy"
    ? {
        key: "Permissions-Policy",
        value:
          'camera=(self "https://openvid.dev" "http://localhost:3210"), microphone=(self "https://openvid.dev" "http://localhost:3210"), display-capture=(self "https://openvid.dev" "http://localhost:3210"), geolocation=()',
      }
    : header,
);

const beadsViewerFrameHeaders = [
  ...securityHeaders.filter((header) => header.key !== "X-Frame-Options"),
  { key: "X-Frame-Options", value: "SAMEORIGIN" },
];

/** @type {import('next').NextConfig} */
const nextConfig = {
  // Defence in depth: no next/image usage exists in app/ (confirmed by grep), and the
  // Image Optimization API has shipped unauthenticated RCE advisories (e.g. AVIF handling,
  // GHSA-2xp9-vwfh-vxw4). Disabling optimization removes /_next/image as an attack surface
  // even though nothing currently calls it.
  images: {
    unoptimized: true,
  },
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
  // The production CI build has no persistent webpack cache. Collect server
  // traces alongside the client bundle instead of serializing both passes.
  ...(process.env.HSM_WEBPACK_CACHE === "0" && {
    experimental: { webpackBuildWorker: true, parallelServerBuildTraces: true },
  }),
  outputFileTracingIncludes: {
    "/api/operator-dictation": [
      "./scripts/parakeet-redux-stt.py",
      "./scripts/requirements-parakeet-redux.txt",
    ],
  },
  allowedDevOrigins: ["127.0.0.1", "localhost"],
  turbopack: {
    root: __dirname,
  },
  webpack(config) {
    config.experiments = {
      ...config.experiments,
      asyncWebAssembly: true,
    };
    if ((process.env.HSM_WEBPACK_CACHE ?? "").trim() === "0") {
      config.cache = false;
    }
    return config;
  },
  // `/api/company/*` and `/api/console/*` are proxied by App Route handlers (see app/api/company, app/api/console).
  async headers() {
    return [
      {
        source: "/vendor/effectcraft/:path*",
        headers: beadsViewerFrameHeaders,
      },
      {
        source: "/api/beads-viewer",
        headers: beadsViewerFrameHeaders,
      },
      {
        source: "/workspace/openvid",
        headers: openvidHeaders,
      },
      {
        source: "/workspace/openvid/:path*",
        headers: openvidHeaders,
      },
      {
        source: "/((?!api/beads-viewer|vendor/effectcraft/|workspace/openvid(?:/|$)).*)",
        headers: securityHeaders,
      },
    ];
  },
};

export default nextConfig;
