import { copyFile, mkdir, readFile } from "node:fs/promises";
import { resolve } from "node:path";

const packageRoot = resolve(import.meta.dirname, "..");
const repositoryRoot = resolve(packageRoot, "../..");
const target = resolve(packageRoot, "dist/assets");
const assets = ["install.sh", "docker-compose.company-os.yml"];

await mkdir(target, { recursive: true });

for (const asset of assets) {
  const source = resolve(repositoryRoot, asset);
  const body = await readFile(source, "utf8");
  if (asset === "install.sh" && !body.includes("HSM-II Company OS installer")) {
    throw new Error(`refusing to package an unrecognized installer: ${source}`);
  }
  if (asset === "docker-compose.company-os.yml" && !body.includes("name: company-os")) {
    throw new Error(`refusing to package an unrecognized Compose definition: ${source}`);
  }
  await copyFile(source, resolve(target, asset));
}

const qualityPack = "company-os-quality-pack.v1.json";
const qualityPackSource = resolve(repositoryRoot, "config", qualityPack);
const qualityPackBody = JSON.parse(await readFile(qualityPackSource, "utf8"));
if (qualityPackBody.schema !== "hsm.company_os_quality_pack.v1" || qualityPackBody.readOnly !== true) {
  throw new Error(`refusing to package an unrecognized quality pack: ${qualityPackSource}`);
}
await copyFile(qualityPackSource, resolve(target, qualityPack));

// Turbopack's console root cannot import sibling services. Keep its browser
// action adapter byte-identical to the canonical, browser-safe source.
const consoleActionTarget = resolve(repositoryRoot, "web/company-console/app/lib/generated/company-os-action-system.ts");
await mkdir(resolve(consoleActionTarget, ".."), { recursive: true });
await copyFile(resolve(packageRoot, "src/action-system.ts"), consoleActionTarget);
