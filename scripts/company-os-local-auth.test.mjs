import test from "node:test";
import assert from "node:assert/strict";
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, resolve } from "node:path";
import { spawnSync } from "node:child_process";

const repoRoot = resolve(import.meta.dirname, "..");
const helper = resolve(repoRoot, "scripts/company-os-local-auth.sh");
const launcher = resolve(repoRoot, "scripts/company-os-up.sh");
const mcpLauncher = resolve(repoRoot, "scripts/company-os-mcp-server.sh");
const generatedBearer = "ab".repeat(32);
const generatedCredentialsKey = `base64:${Buffer.alloc(32, 7).toString("base64")}`;

// The probes below hand the helper a throwaway directory as "$ROOT", so every
// repository file the helper resolves through "$ROOT" must exist inside the
// fixture. Derive that list from the helper itself rather than maintaining it by
// hand: a newly added "$ROOT" reference is then staged automatically instead of
// surfacing later as an unrelated-looking "Cannot find module" failure.
const helperSource = readFileSync(helper, "utf8");
const stagedRootPaths = [
  ...new Set(
    Array.from(helperSource.matchAll(/\$\{?ROOT\}?\/([A-Za-z0-9._/-]+)/g), (match) => match[1]),
  ),
];
assert.ok(
  stagedRootPaths.length > 0,
  "helper must resolve at least one repository path through $ROOT",
);

// A fixture doubles as "$ROOT" and as the private auth home, so defaulted key
// paths stay inside the temp directory instead of leaking into ~/.hsmii.
function createFixture(prefix) {
  const fixture = mkdtempSync(resolve(tmpdir(), prefix));
  for (const relativePath of stagedRootPaths) {
    const staged = resolve(fixture, relativePath);
    mkdirSync(dirname(staged), { recursive: true });
    copyFileSync(resolve(repoRoot, relativePath), staged);
  }
  return fixture;
}

function runBootstrap(authRoot, extraEnv = {}) {
  const probe = [
    "set -euo pipefail",
    'ROOT="$1"',
    'source "$2"',
    'material="$(IFS= read -r line < "$HSM_COMPANY_API_BEARER_FILE"; printf %s "$line")"',
    '[[ "${HSM_COMPANY_API_BEARER_TOKEN:-}" == "$material" ]]',
    'printf "allow=%s principal_required=%s delegation_required=%s token_set=yes\\n" "$HSM_COMPANY_API_ALLOW_NO_AUTH" "$HSM_WORK_PACKAGE_REQUIRE_PRINCIPAL_TOKEN" "$HSM_WORK_PACKAGE_ENFORCE_DELEGATION"',
  ].join("; ");
  return spawnSync("bash", ["-c", probe, "company-os-auth-probe", authRoot, helper], {
    cwd: repoRoot,
    encoding: "utf8",
    env: {
      ...process.env,
      HSM_COMPANY_OS_AUTH_HOME: authRoot,
      HSM_COMPANY_API_BEARER_FILE: resolve(authRoot, "company-api.bearer"),
      HSM_COMPANY_API_ALLOW_NO_AUTH: "1",
      HSM_COMPANY_API_BEARER_TOKEN: "",
      HSM_COMPANY_API_TOKEN: "",
      HSM_COMPANY_CREDENTIALS_KEY: "",
      HSM_COMPANY_CREDENTIALS_KEY_FILE: resolve(authRoot, "company-credentials.key"),
      ...extraEnv,
    },
  });
}

test("normal local bootstrap persists a private bearer and reuses it on restart", () => {
  const fixture = createFixture("hsm-local-auth-");
  const binDir = resolve(fixture, "bin");
  const argvLog = resolve(fixture, "generator.argv");
  mkdirSync(binDir);
  const fakeOpenSsl = resolve(binDir, "openssl");
  writeFileSync(
    fakeOpenSsl,
    `#!/usr/bin/env bash\nprintf '%s\\n' "$*" >>"${argvLog}"\nprintf '%s\\n' '${generatedBearer}'\n`,
    { mode: 0o700 },
  );
  chmodSync(fakeOpenSsl, 0o700);

  const env = { PATH: `${binDir}${delimiter}${process.env.PATH ?? ""}` };
  const first = runBootstrap(fixture, env);
  assert.equal(first.status, 0, first.stderr || first.stdout);

  const bearerFile = resolve(fixture, "company-api.bearer");
  const firstBearer = readFileSync(bearerFile, "utf8").trim();
  assert.equal(firstBearer, generatedBearer);
  assert.equal(statSync(bearerFile).mode & 0o777, 0o600);
  assert.equal(first.stdout, "allow=0 principal_required=1 delegation_required=1 token_set=yes\n");
  assert.doesNotMatch(`${first.stdout}${first.stderr}`, new RegExp(firstBearer));
  assert.deepEqual(readFileSync(argvLog, "utf8").trim().split("\n"), [
    "rand -hex 32",
    "rand -base64 32",
  ]);
  assert.doesNotMatch(readFileSync(argvLog, "utf8"), new RegExp(firstBearer));

  writeFileSync(fakeOpenSsl, "#!/usr/bin/env bash\nexit 91\n", { mode: 0o700 });
  chmodSync(bearerFile, 0o644);
  const second = runBootstrap(fixture, env);
  assert.equal(second.status, 0, second.stderr || second.stdout);
  assert.equal(readFileSync(bearerFile, "utf8").trim(), firstBearer);
  assert.equal(statSync(bearerFile).mode & 0o777, 0o600);
  assert.equal(second.stdout, "allow=0 principal_required=1 delegation_required=1 token_set=yes\n");
  assert.doesNotMatch(`${second.stdout}${second.stderr}`, new RegExp(firstBearer));
});

test("local bootstrap persists a private credential-encryption key and reuses it", () => {
  const fixture = createFixture("hsm-local-credentials-");
  const first = runBootstrap(fixture);
  assert.equal(first.status, 0, first.stderr || first.stdout);
  const keyFile = resolve(fixture, "company-credentials.key");
  const firstKey = readFileSync(keyFile, "utf8").trim();
  assert.match(
    firstKey,
    /^base64:[A-Za-z0-9+/]{42}[AEIMQUYcgkosw048]=$|^base64:[A-Za-z0-9+/]{43}=$/,
  );
  assert.equal(statSync(keyFile).mode & 0o777, 0o600);
  assert.doesNotMatch(
    `${first.stdout}${first.stderr}`,
    new RegExp(firstKey.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
  );

  const second = runBootstrap(fixture);
  assert.equal(second.status, 0, second.stderr || second.stdout);
  assert.equal(readFileSync(keyFile, "utf8").trim(), firstKey);
});

test("local bootstrap creates a separate asymmetric run-capability keypair", () => {
  const fixture = createFixture("hsm-run-capability-keys-");
  const privateFile = resolve(fixture, "run-capability.key");
  const publicFile = resolve(fixture, "run-capability.pub");
  const first = runBootstrap(fixture, {
    HSM_RUN_CAPABILITY_SIGNING_KEY_FILE: privateFile,
    HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE: publicFile,
  });
  assert.equal(first.status, 0, first.stderr || first.stdout);
  const privateValue = readFileSync(privateFile, "utf8").trim();
  const publicValue = readFileSync(publicFile, "utf8").trim();
  assert.match(privateValue, /^base64:[A-Za-z0-9+/]{43}=$/);
  assert.match(publicValue, /^base64:[A-Za-z0-9+/]{43}=$/);
  assert.notEqual(privateValue, publicValue);
  assert.equal(statSync(privateFile).mode & 0o777, 0o600);
  assert.equal(statSync(publicFile).mode & 0o777, 0o600);
  // Base64 can contain '+' or '++'. Check literal bytes without printing the key on failure.
  assert.equal(`${first.stdout}${first.stderr}`.includes(privateValue), false);

  const second = runBootstrap(fixture, {
    HSM_RUN_CAPABILITY_SIGNING_KEY_FILE: privateFile,
    HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE: publicFile,
  });
  assert.equal(second.status, 0, second.stderr || second.stdout);
  assert.equal(`${second.stdout}${second.stderr}`.includes(privateValue), false);
  assert.equal(readFileSync(privateFile, "utf8").trim(), privateValue);
  assert.equal(readFileSync(publicFile, "utf8").trim(), publicValue);
});

test("explicit credential-encryption key is not copied into the local key file", () => {
  const fixture = createFixture("hsm-explicit-credentials-");
  const explicitKey = generatedCredentialsKey;
  const keyFile = resolve(fixture, "company-credentials.key");
  const result = runBootstrap(fixture, {
    HSM_COMPANY_CREDENTIALS_KEY: explicitKey,
    HSM_COMPANY_CREDENTIALS_KEY_FILE: keyFile,
  });
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.throws(() => readFileSync(keyFile, "utf8"), /ENOENT/);
  assert.doesNotMatch(
    `${result.stdout}${result.stderr}`,
    new RegExp(explicitKey.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
  );
});

test("no-auth remains available only through the explicit test opt-in", () => {
  const fixture = createFixture("hsm-local-auth-test-opt-in-");
  const probe = [
    "set -euo pipefail",
    'ROOT="$1"',
    'source "$2"',
    'printf "allow=%s principal_required=%s delegation_required=%s token_set=%s\\n" "$HSM_COMPANY_API_ALLOW_NO_AUTH" "$HSM_WORK_PACKAGE_REQUIRE_PRINCIPAL_TOKEN" "$HSM_WORK_PACKAGE_ENFORCE_DELEGATION" "${HSM_COMPANY_API_BEARER_TOKEN:+yes}"',
  ].join("; ");
  const result = spawnSync("bash", ["-c", probe, "company-os-auth-probe", fixture, helper], {
    cwd: repoRoot,
    encoding: "utf8",
    env: {
      ...process.env,
      HSM_COMPANY_OS_TEST_ALLOW_NO_AUTH: "1",
      HSM_COMPANY_API_BEARER_FILE: resolve(fixture, "company-api.bearer"),
      HSM_COMPANY_API_BEARER_TOKEN: "",
      HSM_COMPANY_API_TOKEN: "",
    },
  });

  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.equal(result.stdout, "allow=1 principal_required=0 delegation_required=0 token_set=\n");
});

test("platform authority is explicit, private, and separate from the tenant transport bearer", () => {
  const fixture = createFixture("hsm-platform-auth-");
  const platformFile = resolve(fixture, "platform.token");
  const platformToken = "cd".repeat(32);
  const probe = [
    "set -euo pipefail",
    'ROOT="$1"',
    'source "$2"',
    'platform_material="$(IFS= read -r line < "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE"; printf %s "$line")"',
    '[[ "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN" == "$platform_material" ]]',
    '[[ "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN" != "$HSM_COMPANY_API_BEARER_TOKEN" ]]',
    'printf "principal=%s platform_set=yes\n" "$HSM_COMPANY_OS_PLATFORM_PRINCIPAL"',
  ].join("; ");
  const result = spawnSync(
    "bash",
    ["-c", probe, "company-os-platform-auth-probe", fixture, helper],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...process.env,
        HSM_COMPANY_OS_AUTH_HOME: fixture,
        HSM_COMPANY_API_BEARER_FILE: resolve(fixture, "company-api.bearer"),
        HSM_COMPANY_API_BEARER_TOKEN: "transport-token",
        HSM_COMPANY_API_TOKEN: "",
        HSM_COMPANY_OS_PLATFORM_PRINCIPAL: "local-platform-operator",
        HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE: platformFile,
        HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN: platformToken,
        HSM_COMPANY_CREDENTIALS_KEY: generatedCredentialsKey,
      },
    },
  );

  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.equal(result.stdout, "principal=local-platform-operator platform_set=yes\n");
  assert.equal(readFileSync(platformFile, "utf8").trim(), platformToken);
  assert.equal(statSync(platformFile).mode & 0o777, 0o600);
  assert.doesNotMatch(`${result.stdout}${result.stderr}`, new RegExp(platformToken));
});

test("platform token without a named platform principal fails closed", () => {
  const fixture = createFixture("hsm-platform-auth-invalid-");
  const result = runBootstrap(fixture, {
    HSM_COMPANY_OS_PLATFORM_PRINCIPAL: "",
    HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN: "orphaned-platform-token",
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /requires HSM_COMPANY_OS_PLATFORM_PRINCIPAL/);
  assert.doesNotMatch(`${result.stdout}${result.stderr}`, /orphaned-platform-token/);
});

test("platform authority rejects a pre-existing token equal to the transport bearer", () => {
  const fixture = createFixture("hsm-platform-auth-collision-");
  const sharedToken = "ef".repeat(32);
  const bearerFile = resolve(fixture, "company-api.bearer");
  const platformFile = resolve(fixture, "platform.token");
  writeFileSync(bearerFile, `${sharedToken}\n`, { mode: 0o600 });
  writeFileSync(platformFile, `${sharedToken}\n`, { mode: 0o600 });
  const result = runBootstrap(fixture, {
    HSM_COMPANY_API_BEARER_FILE: bearerFile,
    HSM_COMPANY_OS_PLATFORM_PRINCIPAL: "local-platform-operator",
    HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE: platformFile,
    HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN: "",
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /must differ from the transport bearer/);
  assert.doesNotMatch(`${result.stdout}${result.stderr}`, new RegExp(sharedToken));
});

test("platform authority rejects weak persisted token material", () => {
  const fixture = createFixture("hsm-platform-auth-weak-");
  const platformFile = resolve(fixture, "platform.token");
  writeFileSync(platformFile, "too-short\n", { mode: 0o600 });
  const result = runBootstrap(fixture, {
    HSM_COMPANY_OS_PLATFORM_PRINCIPAL: "local-platform-operator",
    HSM_COMPANY_OS_PLATFORM_PRINCIPAL_FILE: platformFile,
    HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN: "",
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /at least 32 characters/);
  assert.doesNotMatch(`${result.stdout}${result.stderr}`, /too-short/);
});

test("company-os-up wires auth after env loading without putting the bearer on argv", () => {
  const source = readFileSync(launcher, "utf8");
  const authSource = 'source "$ROOT/scripts/company-os-local-auth.sh"';
  assert.ok(source.includes(authSource), "launcher must source the local auth helper");
  assert.ok(
    source.indexOf(authSource) > source.indexOf("config/env-files.txt"),
    "auth helper must override insecure values loaded from env files",
  );
  assert.doesNotMatch(
    source,
    /hsm_console[^\n]*HSM_COMPANY_API_BEARER_TOKEN|HSM_COMPANY_API_BEARER_TOKEN[^\n]*hsm_console/,
  );
});

test("company-os-up refuses env files readable by group or other users", () => {
  const source = readFileSync(launcher, "utf8");
  const functionStart = source.indexOf("assert_private_env_file() {");
  const functionEnd = source.indexOf("\n}\n\nCC=", functionStart);
  assert.notEqual(functionStart, -1, "private env-file guard must exist");
  assert.notEqual(functionEnd, -1, "env-file guard must be independently extractable");
  const functionSource = source.slice(functionStart, functionEnd + 2);

  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-env-mode-"));
  const envFile = resolve(fixture, ".env.local");
  writeFileSync(envFile, "AWS_SECRET_ACCESS_KEY=not-printed\n", { mode: 0o644 });
  const refused = spawnSync(
    "bash",
    ["-c", `${functionSource}\nassert_private_env_file "$1"`, "env-mode-probe", envFile],
    { cwd: repoRoot, encoding: "utf8" },
  );
  assert.notEqual(refused.status, 0);
  assert.match(refused.stderr, /chmod 600/);
  assert.doesNotMatch(`${refused.stdout}${refused.stderr}`, /not-printed/);

  chmodSync(envFile, 0o600);
  const accepted = spawnSync(
    "bash",
    ["-c", `${functionSource}\nassert_private_env_file "$1"`, "env-mode-probe", envFile],
    { cwd: repoRoot, encoding: "utf8" },
  );
  assert.equal(accepted.status, 0, accepted.stderr || accepted.stdout);
});

test("launcher health checks send the bearer over curl config stdin, never argv", () => {
  const source = readFileSync(launcher, "utf8");
  const functionStart = source.indexOf("company_api_curl() {");
  const functionEnd = source.indexOf("\n}\n\n# Own the whole local supervisor tree", functionStart);
  assert.notEqual(functionStart, -1, "authenticated curl helper must exist");
  assert.notEqual(functionEnd, -1, "authenticated curl helper must be independently extractable");
  const functionSource = source.slice(functionStart, functionEnd + 2);

  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-company-api-curl-"));
  const binDir = resolve(fixture, "bin");
  const argvLog = resolve(fixture, "curl.argv");
  const stdinLog = resolve(fixture, "curl.stdin");
  mkdirSync(binDir);
  writeFileSync(
    resolve(binDir, "curl"),
    '#!/usr/bin/env bash\nprintf "%s\\n" "$*" >"$HSM_TEST_CURL_ARGV"\ncat >"$HSM_TEST_CURL_STDIN"\nprintf "healthy\\n"\n',
    { mode: 0o700 },
  );

  const bearer = 'transport-"secret\\value"';
  const result = spawnSync(
    "bash",
    [
      "-c",
      `${functionSource}\ncompany_api_curl -sfS -m 2 http://127.0.0.1:3847/api/company/health`,
    ],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...process.env,
        PATH: `${binDir}${delimiter}${process.env.PATH ?? ""}`,
        HSM_COMPANY_API_ALLOW_NO_AUTH: "0",
        HSM_COMPANY_API_BEARER_TOKEN: bearer,
        HSM_TEST_CURL_ARGV: argvLog,
        HSM_TEST_CURL_STDIN: stdinLog,
      },
    },
  );

  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.equal(result.stdout, "healthy\n");
  assert.equal(
    readFileSync(argvLog, "utf8").trim(),
    "--config - -sfS -m 2 http://127.0.0.1:3847/api/company/health",
  );
  assert.doesNotMatch(readFileSync(argvLog, "utf8"), /transport-/);
  assert.equal(
    readFileSync(stdinLog, "utf8"),
    'header = "Authorization: Bearer transport-\\"secret\\\\value\\""\n',
  );
  assert.doesNotMatch(`${result.stdout}${result.stderr}`, /transport-/);

  const healthCallSites = source.match(/company_api_curl -sfS -m [12] "\$HEALTH_URL"/g) ?? [];
  assert.equal(healthCallSites.length, 3);
  assert.doesNotMatch(source, /(?<!company_api_)curl -sfS -m [12] "\$HEALTH_URL"/);
});

test("MCP launcher loads the canonical private bearer and principal binding without disclosing them", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-mcp-auth-"));
  const bearerFile = resolve(fixture, "company-os-api.bearer");
  const bindingFile = resolve(fixture, "company-binding.env");
  const bearer = "transport-secret-123";
  const principal = "hsmp_principal-secret-456";
  writeFileSync(bearerFile, `${bearer}\n`, { mode: 0o600 });
  writeFileSync(
    bindingFile,
    `HSM_COMPANY_ID=0af683d6-f3f5-486d-940b-b5836ca795dc\nHSM_PRINCIPAL_TOKEN=${principal}\n`,
    { mode: 0o600 },
  );

  const result = spawnSync(mcpLauncher, [], {
    cwd: repoRoot,
    encoding: "utf8",
    env: {
      ...process.env,
      HSM_COMPANY_OS_BINDING_FILE: bindingFile,
      HSM_COMPANY_API_BEARER_FILE: bearerFile,
      HSM_COMPANY_OS_MCP_AUTH_PROBE: "1",
    },
  });
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.equal(result.stdout, "bearer_set=yes principal_set=yes company_set=yes\n");
  assert.doesNotMatch(`${result.stdout}${result.stderr}`, new RegExp(bearer));
  assert.doesNotMatch(`${result.stdout}${result.stderr}`, new RegExp(principal));
});

test("MCP launcher loads an optional mode-0600 private corpus binding", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-mcp-corpus-"));
  const bearerFile = resolve(fixture, "company-os-api.bearer");
  const bindingFile = resolve(fixture, "company-binding.env");
  const corpusBinding = resolve(fixture, "active-corpus.env");
  writeFileSync(bearerFile, "transport-secret\n", { mode: 0o600 });
  writeFileSync(
    bindingFile,
    "HSM_COMPANY_ID=0af683d6-f3f5-486d-940b-b5836ca795dc\nHSM_PRINCIPAL_TOKEN=principal-secret\n",
    { mode: 0o600 },
  );
  writeFileSync(
    corpusBinding,
    `HSM_AI_CORPUS_INDEX=${resolve(fixture, "semantic-index.sqlite3")}\nHSM_AI_CORPUS_SHA256=${"a".repeat(64)}\n`,
    { mode: 0o600 },
  );

  const result = spawnSync(mcpLauncher, [], {
    cwd: repoRoot,
    encoding: "utf8",
    env: {
      ...process.env,
      HSM_COMPANY_OS_BINDING_FILE: bindingFile,
      HSM_COMPANY_API_BEARER_FILE: bearerFile,
      HSM_AI_CORPUS_BINDING_FILE: corpusBinding,
      HSM_AI_CORPUS_INDEX: "",
      HSM_AI_CORPUS_SHA256: "",
      HSM_COMPANY_OS_MCP_CORPUS_PROBE: "1",
    },
  });
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.equal(result.stdout, "corpus_set=yes digest_set=yes\n");
  assert.doesNotMatch(`${result.stdout}${result.stderr}`, /semantic-index|a{64}/);
});
