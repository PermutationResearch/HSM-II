import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";

/** Set on the launcher's environment so it never hands a verb back to the operator CLI. */
export const FROM_CLI_ENV = "COMPANY_OS_FROM_CLI";

/**
 * The stack launcher that owns lifecycle verbs (`up`, `down`, `stack status`,
 * install, …): COMPANY_OS_LAUNCHER when set, else the source checkout's
 * `scripts/company-os` next to this package.
 */
export function findLauncher(env: Record<string, string | undefined> = process.env): string | undefined {
  const configured = env.COMPANY_OS_LAUNCHER?.trim();
  if (configured) return existsSync(configured) ? configured : undefined;
  const checkout = fileURLToPath(new URL("../../../scripts/company-os", import.meta.url));
  return existsSync(checkout) ? checkout : undefined;
}

export class LauncherMissingError extends Error {
  constructor(verb: string) {
    super(
      `\`company-os ${verb}\` is a local stack command and needs the Company OS launcher: run it from a source checkout (./company-os ${verb}) or set COMPANY_OS_LAUNCHER to the installed launcher.`,
    );
    this.name = "LauncherMissingError";
  }
}

/** Run the launcher with inherited stdio and resolve its exit code. */
export async function runLauncher(args: readonly string[], env: Record<string, string | undefined> = process.env): Promise<number> {
  const launcher = findLauncher(env);
  if (!launcher) throw new LauncherMissingError(args[0] ?? "up");
  return await new Promise<number>((resolve, reject) => {
    const child = spawn("bash", [launcher, ...args], { stdio: "inherit", env: { ...env, [FROM_CLI_ENV]: "1" } });
    child.once("error", reject);
    child.once("exit", (code, signal) => resolve(code ?? (signal ? 128 : 1)));
  });
}
