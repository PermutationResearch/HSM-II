import { Sandbox } from "e2b";

// Keep the SDK optional for local runs. A read-only request validates the key
// before any paid work. Do not persist the result or expose sandbox metadata.
export async function connect() {
  await Sandbox.list({ limit: 1, requestTimeoutMs: 15_000 }).nextItems();
  return Sandbox;
}
