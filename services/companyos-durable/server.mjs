import { BACKGROUND_CONTEXT } from "@earendil-works/chord/context";
import { resolveSessionStorage } from "./storage.mjs";
import { openNodeRuntime } from "./node-host.mjs";
import { listenHttp } from "./http-host.mjs";

async function main() {
  process.umask(0o077);
  const token = process.env.COMPANYOS_HTTP_TOKEN;
  if (!token || token.length < 16) throw new Error("COMPANYOS_HTTP_TOKEN must contain at least 16 characters.");
  const runtime = await openNodeRuntime(await resolveSessionStorage(), BACKGROUND_CONTEXT);
  let host;
  try { host = await listenHttp(runtime, { token, port: Number(process.env.COMPANYOS_HTTP_PORT ?? 8787) }); }
  catch (error) { await runtime.close(); throw error; }
  console.log(`companyos durable HTTP · http://127.0.0.1:${host.address.port}`);
  let stopping = false;
  const stop = async () => {
    if (stopping) return;
    stopping = true;
    try { await host.close(); await runtime.close(); }
    catch (error) { console.error(error.message); process.exitCode = 1; }
  };
  process.once("SIGINT", stop);
  process.once("SIGTERM", stop);
}
main().catch(error => { console.error(`companyos: ${error.message}`); process.exitCode = 1; });
