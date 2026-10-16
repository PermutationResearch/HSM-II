import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vitest/config";

// Tests run in workerd through the Cloudflare Vitest plugin. Models are the
// pi-ai "faux" provider and Company OS is a fake answered from test code; no
// network, no Cloudflare account and no API keys are used.
export default defineConfig({
  plugins: [
    cloudflareTest({
      wrangler: { configPath: "./wrangler.toml" },
      miniflare: {
        bindings: {
          MODEL_PROVIDER: "faux",
          MODEL_ID: "faux-agent",
          COMPACTOR_MODEL_ID: "faux-compactor",
          COMPANY_OS_API_BASE: "https://companyos.test",
          COMPANY_OS_BEARER_TOKEN: "test-transport-token",
          COMPANY_OS_PRINCIPAL_TOKEN: "test-principal-token",
          ALLOW_LEGACY_OPERATOR_AGENTS: "true",
          COMPANY_OS_AGENT_TOKENS: JSON.stringify(Object.fromEntries(Array.from({ length: 9 }, (_, i) => [`11111111-1111-4111-8111-111111111111:33333333-3333-4333-8333-${String(i+1).padStart(12, "0")}`, `test-agent-token-${i+1}-secret`]))),
          OPERATOR_TOKEN: "test-operator-token-0123456789abcdef",
          OPTCHAT_VIEW_BYTES: "1200",
          // Tests drive sweeps through the alarm or sweepWorld(); none fire on their own.
          WORLD_STEWARD_INTERVAL_MS: "3600000",
        },
      },
    }),
  ],
  // One workerd at a time: parallel runtimes on a loaded machine failed to
  // start (ECONNRESET) and slowed tests past their timeouts.
  test: { testTimeout: 60_000, hookTimeout: 60_000, fileParallelism: false },
});
