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
