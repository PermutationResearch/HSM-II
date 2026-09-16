import { z } from "zod";
import { resolveDesktopHostBinding, resolveDesktopMcpConfig, type DesktopMcpEnvironment } from "./config.js";

const Status = z.object({
  schema: z.literal("hsm.company_os.desktop_local_status.v1"),
  company_id: z.string().uuid(),
  configured: z.literal(true),
  authorized_for_principal: z.literal(true),
  adapter: z.object({
    adapter_id: z.string().uuid(),
    generation: z.number().int().positive(),
    status: z.literal("healthy"),
  }),
});

/** Resolve the live adapter from the authenticated host, not provider metadata. */
export async function discoverDesktopMcpConfig(
  env: DesktopMcpEnvironment = process.env,
  fetchImpl: typeof fetch = fetch,
) {
  const binding = resolveDesktopHostBinding(env);
  const response = await fetchImpl(`${binding.apiBase}/api/company/companies/${binding.companyId}/desktop/local-status`, {
    headers: {
      authorization: `Bearer ${binding.bearerToken}`,
      "x-hsm-principal-token": binding.principalToken,
      "x-hsm-principal-company-id": binding.companyId,
    },
    redirect: "error",
    signal: AbortSignal.timeout(15_000),
  });
  if (!response.ok || !response.body) throw new Error(`Desktop adapter discovery returned HTTP ${response.status}`);
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      size += value.byteLength;
      if (size > 64 * 1024) throw new Error("Desktop adapter status exceeds 64 KiB");
      chunks.push(value);
    }
  } finally {
    await reader.cancel();
    reader.releaseLock();
  }
  const status = Status.parse(JSON.parse(Buffer.concat(chunks).toString("utf8")));
  if (status.company_id !== binding.companyId) throw new Error("Desktop adapter belongs to a different company");
  return resolveDesktopMcpConfig({
    ...env,
    HSM_COMPANY_DESKTOP_ADAPTER_ID: status.adapter.adapter_id,
    HSM_COMPANY_DESKTOP_ADAPTER_GENERATION: String(status.adapter.generation),
    HSM_COMPANY_DESKTOP_ADAPTER_HEALTHY: "1",
  });
}
