import "server-only";

/** Credentials stay on the server and are never forwarded from browser headers. */
export type SentinelReputationRequest = { url: string; headers: { Accept: string; "x-api-key": string } };
export function sentinelReputationRequest(query: string): SentinelReputationRequest {
  if (!/^(company:[^:]+:agent:[^:]+|tool:[^:]+:[^:]+:[^:]+|connector:[^:]+|domain:[^:]+)$/.test(query)) throw new Error("Supported stable agent, tool, connector or domain identity required");
  const base = (process.env.HSM_REPUTATION_API_URL ?? process.env.HSM_SENTINEL_REPUTATION_URL ?? "http://127.0.0.1:8091").replace(/\/+$/, "");
  const key = process.env.HSM_REPUTATION_API_KEY?.trim();
  if (!key) throw new Error("Sentinel reputation is not configured");
  const url = new URL(`${base}/api/sentinel/reputation`);
  url.searchParams.set("query", query);
  return { url: url.toString(), headers: { Accept: "application/json", "x-api-key": key } };
}
