// Refresh the native build's offline model directory and comparison data.
// Only published metadata belongs here. Never copy account config or sessions.
import { readFile, writeFile, mkdir } from "node:fs/promises";
const from = new URL("../external/company-os-t3/company/", import.meta.url);
const to = new URL("../external/company-os-desktop/crates/", import.meta.url);
const models = JSON.parse(await readFile(new URL("directory.json", from), "utf8"));
const license = await readFile(new URL("directory.LICENSE", from), "utf8");
// Missing benchmarks must not exclude models from provider discovery.
const directory = models.map(({ id, label, context }) => JSON.stringify({ id, label, context }));
const metrics = models
  .filter((m) => m.price != null || m.int != null || m.tps != null)
  .map(({ id, int, price, tps }) => JSON.stringify(id) + ":" + JSON.stringify({ int, price, tps }));
const files = {
  "harness/src/company_directory.json": "[\n" + directory.join(",\n") + "\n]\n",
  "harness/src/company_directory.LICENSE": license,
  "ui/src/pickers/metrics.json": "{\n" + metrics.join(",\n") + "\n}\n",
  "ui/src/pickers/metrics.LICENSE": license,
  "ui/src/pickers/pool_score.rs": await readFile(
    new URL("../services/company-os-local/src/pool_score.rs", import.meta.url),
    "utf8",
  ),
};
for (const [name, text] of Object.entries(files)) {
  const path = new URL(name, to);
  const existing = await readFile(path, "utf8").catch((error) => {
    if (error.code !== "ENOENT") throw error;
  });
  if (existing === text) continue;
  if (process.argv.includes("--check")) throw Error("Out of date " + name);
  await mkdir(new URL(".", path), { recursive: true });
  await writeFile(path, text);
}
console.log(directory.length, "models in directory,", metrics.length, "with estimates");
