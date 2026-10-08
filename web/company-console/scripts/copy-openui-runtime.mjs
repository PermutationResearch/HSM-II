import fs from "node:fs";
import path from "node:path";

/** Packaging must fail if the generated runtime is missing or stale. */
export function copyOpenuiRuntime(appRoot, standaloneRoot) {
  const relative = path.join("public", "vendor", "openui", "renderer.js");
  const source = path.join(appRoot, relative);
  const generated = path.resolve(appRoot, "../../integrations/company-os-openui/dist/renderer.js");
  const expected = fs.readFileSync(generated);
  if (!fs.readFileSync(source).equals(expected)) throw new Error("OpenUI public runtime is stale; rebuild the shared library.");
  const destination = path.join(standaloneRoot, relative);
  fs.mkdirSync(path.dirname(destination), { recursive: true });
  fs.copyFileSync(source, destination);
}
