/**
 * `/run` driver selection. The harness runs Claude Code only.
 *
 * The former `company` driver proxied Rust `execute-worker` and re-derived a
 * second completion lifecycle from its event stream. Company task execution and
 * settlement belong to the Rust runtime, and a governed Claude Code task runs
 * through the `vendor_cli` lane (`services/vendor-cli-shim`). A request or
 * environment that still selects `company` is refused instead of silently
 * running Claude Code in its place.
 */

export const CLAUDE_DRIVERS = ['claude', 'claude_cli'] as const;

export const COMPANY_DRIVER_RETIRED =
  'claude-harness driver "company" is retired: Company tasks run through Rust execute-worker, ' +
  'and governed Claude Code tasks through the vendor_cli lane (services/vendor-cli-shim).';

export type DriverResolution =
  | { ok: true; driver: 'claude' }
  | { ok: false; status: 400 | 410; driver: string; error: string };

export function resolveHarnessDriver(
  requested: string | undefined,
  env: NodeJS.ProcessEnv,
): DriverResolution {
  const driver = (requested ?? env['HSM_HARNESS_DRIVER'] ?? '').trim().toLowerCase();
  if (driver === '' || (CLAUDE_DRIVERS as readonly string[]).includes(driver)) {
    return { ok: true, driver: 'claude' };
  }
  if (driver === 'company') {
    return { ok: false, status: 410, driver, error: COMPANY_DRIVER_RETIRED };
  }
  return {
    ok: false,
    status: 400,
    driver,
    error: `unknown claude-harness driver "${driver}"; supported: ${CLAUDE_DRIVERS.join(', ')}`,
  };
}
