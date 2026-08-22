import { execFile } from "node:child_process";
import { readFileSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);
const PACKAGED_INSTALLER = fileURLToPath(new URL("../dist/assets/install.sh", import.meta.url));
const DEFAULT_IMAGE_REPOSITORY = "ghcr.io/permutationresearch/company-os";

export type BootstrapOptions = {
  installDir?: string;
  installer?: string;
  openBrowser?: boolean;
  apiBase?: string;
  fetchImpl?: typeof fetch;
};

type PackageMetadata = { version?: unknown };

function packageVersion(): string {
  const metadata = JSON.parse(
    readFileSync(new URL("../package.json", import.meta.url), "utf8"),
  ) as PackageMetadata;
  if (typeof metadata.version !== "string" || !/^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(metadata.version)) {
    throw new Error("Company OS package metadata has no valid release version");
  }
  return metadata.version;
}

function installDirectory(path?: string): string {
  return resolve(path ?? process.env.HSMII_HOME ?? process.env.COMPANY_OS_INSTALL_DIR ?? join(homedir(), ".hsm-ii"));
}

export async function bootstrapCompanion(options: BootstrapOptions = {}): Promise<{
  install_dir: string;
  api_base: string;
}> {
  const installDir = installDirectory(options.installDir);
  const fetchImpl = options.fetchImpl ?? fetch;
  const installer = resolve(options.installer ?? PACKAGED_INSTALLER);
  const source = await readFile(installer, "utf8");
  if (!source.startsWith("#!/usr/bin/env bash") || !source.includes("HSM-II Company OS installer")) {
    throw new Error(`Company OS installer failed its identity check: ${installer}`);
  }
  const args = [installer, "--dir", installDir, "--profile", "companion"];
  if (options.openBrowser === false) args.push("--no-open");
  try {
    await execFileAsync("bash", args, {
      maxBuffer: 2 * 1024 * 1024,
      env: {
        ...process.env,
        COMPANY_OS_IMAGE:
          process.env.COMPANY_OS_IMAGE ?? `${DEFAULT_IMAGE_REPOSITORY}:${packageVersion()}`,
      },
    });
  } catch (error) {
    const failure = error as Error & { stderr?: string };
    const detail = failure.stderr?.trim().slice(-4_000);
    throw new Error(`Company OS companion bootstrap failed${detail ? `: ${detail}` : ""}`);
  }
  const apiBase = (options.apiBase ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
  const health = await fetchImpl(`${apiBase}/api/company/health`, {
    redirect: "error",
    signal: AbortSignal.timeout(10_000),
  });
  if (!health.ok) throw new Error(`Company OS health verification failed: HTTP ${health.status}`);
  const payload = (await health.json()) as { postgres_ok?: unknown };
  if (payload.postgres_ok !== true) throw new Error("Company OS health verification did not confirm Postgres");
  return { install_dir: installDir, api_base: apiBase };
}
