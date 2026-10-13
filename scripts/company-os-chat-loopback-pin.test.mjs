// The governed terminal chat entrypoints refuse a remote CLI session before
// any refresh. Needs the built client: npm --prefix services/company-os-mcp-server run build
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const scripts = dirname(fileURLToPath(import.meta.url));
const GOVERNED_LOOPBACK_ERROR = "Governed terminal chat requires a loopback Company OS CLI session. Run `companyos login` against the local Company OS host.";
const RUN_ID = "1b4e28ba-2fa1-41d2-883f-0016d3cca427";
const RECEIPT_ID = "fe91b438-8a7c-4c60-8736-e851978fd47c";
// defaultCliAuth() keeps the CLI session in a private file only on macOS.
const skip = process.platform !== "darwin" && "the CLI session lives in the system keychain off macOS";

function remoteSessionHome() {
  const home = mkdtempSync(join(tmpdir(), "companyos-chat-pin-"));
  const directory = join(home, "Library", "Application Support", "Company OS");
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  const envelope = JSON.stringify({
    schema: "hsm.company_os.cli_refresh.v1",
    // Reserved TLD: if the pin is missing, the refresh fails without reaching a host.
    console_url: "https://company.invalid",
    session_id: "session-1",
    company_id: "44444444-4444-4444-8444-444444444444",
    company_slug: "acme",
    principal: "companyos-cli-remote",
    scopes: ["company_os:tools", "company_os:tasks"],
    refresh_token: "refresh-0",
    refresh_expires_at: "2999-01-01T00:00:00Z",
  });
  writeFileSync(join(directory, "cli-refresh.json"), envelope, { mode: 0o600 });
  return { home, credential: join(directory, "cli-refresh.json"), envelope };
}

function runScript(name, args, home) {
  const env = { ...process.env, HOME: home, HSM_COMPANY_OS_AUTH_HOME: join(home, ".hsmii") };
  for (const key of Object.keys(env)) {
    if (/^HSM_COMPANY_(API|ID|PRINCIPAL)/.test(key) || key === "HSMII_HOME" || key === "COMPANY_OS_CONSOLE_URL") delete env[key];
  }
  return spawnSync(process.execPath, [join(scripts, name), ...args], { env, encoding: "utf8", timeout: 30_000 });
}

for (const [name, args, prefix] of [
  ["company-os-chat.mjs", ["--prompt", "hello"], "companyos chat: "],
  ["company-os-governed-turn-proof.mjs", ["--run-id", RUN_ID, "--receipt", RECEIPT_ID], "proof: "],
]) {
  test(`${name} refuses a remote CLI session before refreshing it`, { skip }, () => {
    const { home, credential, envelope } = remoteSessionHome();
    try {
      const result = runScript(name, args, home);
      assert.equal(result.status, 1, `stdout: ${result.stdout}\nstderr: ${result.stderr}`);
      assert.ok(
        result.stderr.includes(prefix + GOVERNED_LOOPBACK_ERROR),
        `expected the governed loopback refusal, got stderr:\n${result.stderr}`,
      );
      assert.equal(readFileSync(credential, "utf8"), envelope, "the remote session credential is left untouched");
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });
}
