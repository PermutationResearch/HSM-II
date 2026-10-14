/**
 * Environment for a `claude` child process, built from an allowlist.
 *
 * The harness process holds service credentials (Company OS bearer, executor
 * tokens) and whatever the operator's shell exported (GITHUB_TOKEN, cloud
 * keys, database URLs). A model-driven CLI receives only what it needs to run
 * and to reach its own provider. Anything else must be named by the operator
 * in HSM_CLAUDE_HARNESS_ENV_ALLOWLIST or passed explicitly by the caller.
 */

/** Process basics every CLI expects. */
const BASELINE = [
  'PATH',
  'HOME',
  'USER',
  'LOGNAME',
  'SHELL',
  'TMPDIR',
  'TMP',
  'TEMP',
  'LANG',
  'TZ',
  'TERM',
  'COLORTERM',
  'NO_COLOR',
] as const;

const BASELINE_PREFIXES = ['LC_'] as const;

/**
 * The Claude CLI's own provider and configuration surface. The provider
 * credential still passes here until per-session gateway tokens replace it
 * (hsm-per-session-credentials-pdgj.4).
 */
const CLAUDE_CLI = [
  'ANTHROPIC_API_KEY',
  'ANTHROPIC_AUTH_TOKEN',
  'ANTHROPIC_BASE_URL',
  'ANTHROPIC_CUSTOM_HEADERS',
  'ANTHROPIC_MODEL',
  'ANTHROPIC_SMALL_FAST_MODEL',
  'ANTHROPIC_DEFAULT_OPUS_MODEL',
  'ANTHROPIC_DEFAULT_SONNET_MODEL',
  'ANTHROPIC_DEFAULT_HAIKU_MODEL',
  'CLAUDE_CODE_OAUTH_TOKEN',
  'CLAUDE_CONFIG_DIR',
  'CLAUDE_CODE_MAX_OUTPUT_TOKENS',
  'DISABLE_TELEMETRY',
  'DISABLE_AUTOUPDATER',
] as const;

/** Outbound transport settings; they carry no authority of their own. */
const NETWORK = [
  'HTTP_PROXY',
  'HTTPS_PROXY',
  'NO_PROXY',
  'http_proxy',
  'https_proxy',
  'no_proxy',
  'NODE_EXTRA_CA_CERTS',
  'SSL_CERT_FILE',
  'SSL_CERT_DIR',
] as const;

/** Operator-named additions, e.g. AWS_PROFILE for a Bedrock deployment. */
export const OPERATOR_ALLOWLIST_ENV = 'HSM_CLAUDE_HARNESS_ENV_ALLOWLIST';

const FIXED = new Set<string>([...BASELINE, ...CLAUDE_CLI, ...NETWORK]);

function operatorAllowlist(source: NodeJS.ProcessEnv): Set<string> {
  return new Set(
    (source[OPERATOR_ALLOWLIST_ENV] ?? '')
      .split(',')
      .map((name) => name.trim())
      .filter((name) => /^[A-Za-z_][A-Za-z0-9_]*$/.test(name)),
  );
}

/**
 * Copy only allowlisted names from `source`, then apply `explicit` values.
 * `explicit` comes from the harness itself or the Company OS run request,
 * which already decided those values belong in the child.
 */
export function claudeChildEnv(
  source: NodeJS.ProcessEnv,
  explicit: Record<string, string> = {},
): NodeJS.ProcessEnv {
  const extra = operatorAllowlist(source);
  const env: NodeJS.ProcessEnv = {};
  for (const [name, value] of Object.entries(source)) {
    if (value === undefined) continue;
    if (
      FIXED.has(name) ||
      extra.has(name) ||
      BASELINE_PREFIXES.some((prefix) => name.startsWith(prefix))
    ) {
      env[name] = value;
    }
  }
  return { ...env, ...explicit };
}
