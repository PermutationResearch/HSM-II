import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";

function inventory(script, ...args) {
  return JSON.parse(
    execFileSync(process.execPath, ["scripts/" + script + ".mjs", ...args], {
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      timeout: 30000,
    }),
  );
}

// Advisory impact only. No missing edge can take a test out of the full suite.
export function impact(files) {
  if (!files.length) throw Error("Expected repository-relative paths");
  const requested = new Set(files);
  const unmatched = new Set(files);
  const auth = inventory("company-os-mutation-auth-inventory", "--all");
  const receipts = inventory("company-os-mutation-receipt-coverage", "--check");
  const writers = new Map(
    receipts.routes.map((r) => [[r.method, r.path, r.handler_file].join(" "), r]),
  );
  const routes = [];
  for (const row of auth.routes) {
    const handlerFile = row.handler_file ?? row.file;
    if (!requested.has(row.file) && !requested.has(handlerFile)) continue;
    unmatched.delete(row.file);
    unmatched.delete(handlerFile);
    const writer = writers.get([row.method, row.path, handlerFile].join(" "));
    routes.push({
      method: row.method,
      path: row.path,
      registration: row.file,
      handlerFile,
      handler: row.handler,
      entities: Array.from(row.path.matchAll(/:([a-zA-Z0-9_]+)/g), (m) => m[1]),
      scope: row.route_scope ?? null,
      receipt: writer?.receipt_via ?? null,
      receiptCoverage: writer ? (writer.carries_receipt ? "reachable" : "missing") : "unclassified",
    });
  }
  const suites = inventory("ci-suite-inventory", "list")
    .suites.filter(
      (s) => (routes.length && s.id === "rust:workspace") || s.inputs.some((f) => requested.has(f)),
    )
    .map((s) => s.id);
  return { routes, suites, unmapped: [...unmatched] };
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  console.log(JSON.stringify(impact(process.argv.slice(2)), null, 2));
