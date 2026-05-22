import { existsSync } from "fs";
import { join } from "path";
import { execFileSync } from "child_process";

/** Repo root when Next dev runs from web/company-console. */
export function repoRootFromCwd(cwd = process.cwd()): string {
  return cwd.includes("web") ? join(cwd, "..", "..") : cwd;
}

const VENV_DIR = ".venv-meta-harness";

export function metaHarnessVenvPython(repoRoot: string): string {
  return join(repoRoot, VENV_DIR, "bin", "python3");
}

/** Prefer repo venv; bootstrap once if system python lacks yaml/httpx. */
export function resolveMetaHarnessPython(repoRoot: string): string {
  const venvPy = metaHarnessVenvPython(repoRoot);
  if (pythonHasMetaDeps(venvPy)) return venvPy;

  const systemPy = "python3";
  if (pythonHasMetaDeps(systemPy)) return systemPy;

  const req = join(repoRoot, "scripts", "meta-harness", "requirements.txt");
  try {
    execFileSync("python3", ["-m", "venv", join(repoRoot, VENV_DIR)], {
      cwd: repoRoot,
      stdio: "pipe",
    });
    execFileSync(venvPy, ["-m", "pip", "install", "-q", "-r", req], {
      cwd: repoRoot,
      stdio: "pipe",
    });
  } catch {
    return systemPy;
  }

  return pythonHasMetaDeps(venvPy) ? venvPy : systemPy;
}

function pythonHasMetaDeps(python: string): boolean {
  if (!existsSync(python) && python !== "python3") return false;
  try {
    execFileSync(python, ["-c", "import yaml, httpx"], { stdio: "pipe" });
    return true;
  } catch {
    return false;
  }
}
