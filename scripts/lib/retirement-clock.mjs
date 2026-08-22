// The retirement clock for the runtime inventory and the binary catalog.
//
// Lives in its own module so the rules can be proved directly. The contract
// script that CI runs imports this file, so the self-proof exercises the real
// implementation rather than a restatement of it — the alternative was driving
// the whole script in a sandbox, which cannot work: it hard-reads a dozen repo
// paths and shells out to cargo, so it dies long before it reaches these rules.
//
// See the header comment in `scripts/runtime-inventory-contract.mjs` for why
// deadlines exist at all and what makes the extension chain a ratchet.

export const RETIREMENT_OBLIGED = new Set(["migration-only", "retire"]);
export const MAX_EXTENSION_DAYS = 90;
export const DEADLINE_WARN_DAYS = 30;

const ISO_DATE = /^\d{4}-\d{2}-\d{2}$/;
const DAY_MS = 24 * 60 * 60 * 1000;

export function parseIsoDate(value) {
  if (typeof value !== "string" || !ISO_DATE.test(value)) return null;
  const parsed = new Date(`${value}T00:00:00Z`);
  if (Number.isNaN(parsed.getTime())) return null;
  // Reject calendar-invalid dates that Date silently rolls over (2026-02-31).
  if (parsed.toISOString().slice(0, 10) !== value) return null;
  return parsed;
}

/**
 * Resolve "now" for the contract.
 *
 * `HSM_RUNTIME_INVENTORY_TODAY` overrides it so the self-proof can pin a date
 * instead of drifting into failure the day a fixture deadline passes. Returns
 * null on a malformed override, which the caller reports as a failure rather
 * than silently falling back to the real date — a typo'd override that quietly
 * became "today" would make a pinned test suite ambient again.
 */
export function resolveToday(env = process.env) {
  const raw = env.HSM_RUNTIME_INVENTORY_TODAY?.trim();
  if (raw) return { today: parseIsoDate(raw), raw };
  return { today: parseIsoDate(new Date().toISOString().slice(0, 10)), raw: null };
}

const daysBetween = (from, to) => Math.round((to.getTime() - from.getTime()) / DAY_MS);

/**
 * Validate the retirement clock on one inventory or catalog row.
 *
 * `obliged` is passed in rather than derived, because the two ledgers spell the
 * obligation differently: an inventory row carries its own `decision`, while a
 * catalog row only carries a `target` that maps to one.
 *
 * Returns the row's cumulative slipped days so the report can rank offenders.
 */
export function checkRetirementClock(key, row, obliged, today) {
  const failures = [];
  const warnings = [];
  const hasDate = row.retire_by !== undefined && row.retire_by !== null;

  if (!obliged) {
    // A canonical/adapter/research path with a death date is a contradiction:
    // either the decision is wrong or the date is, and guessing which one is
    // how a supported runtime quietly acquires an expiry nobody intended.
    if (hasDate) {
      failures.push(`${key} is not retirement-obliged but carries retire_by=${row.retire_by}`);
    }
    return { failures, warnings, slipped: 0 };
  }

  // A row already recorded as removed has met its obligation. Demanding a date
  // for work that is finished would mean back-filling a deadline nobody was
  // ever held to — bookkeeping that dilutes the live rows this gate exists to
  // pressure. The `status === "removed"` path check elsewhere already proves it
  // stayed gone.
  if (row.status === "removed") return { failures, warnings, slipped: 0 };

  if (!row.retirement_gate?.trim()) {
    failures.push(`${key} is ${row.decision ?? row.target} but names no retirement_gate`);
  }

  const deadline = parseIsoDate(row.retire_by);
  if (!deadline) {
    failures.push(
      `${key} is retirement-obliged but has no valid retire_by date (got ${JSON.stringify(row.retire_by)})`,
    );
    return { failures, warnings, slipped: 0 };
  }

  // Extensions form a chain: each starts where the previous ended, and the last
  // one has to land exactly on the live date. Otherwise retire_by could be
  // edited directly and the approval chain would still look intact.
  const extensions = row.extensions ?? [];
  if (!Array.isArray(extensions)) {
    failures.push(`${key} has a non-array extensions field`);
    return { failures, warnings, slipped: 0 };
  }
  let slipped = 0;
  let previousTo = null;
  extensions.forEach((extension, index) => {
    const label = `${key} extension[${index}]`;
    if (!extension.granted_by?.trim()) failures.push(`${label} has no granted_by`);
    if (!extension.reason?.trim()) failures.push(`${label} has no reason`);
    const from = parseIsoDate(extension.from);
    const to = parseIsoDate(extension.to);
    if (!from || !to) {
      failures.push(`${label} has invalid from/to dates`);
      return;
    }
    const span = daysBetween(from, to);
    if (span <= 0) failures.push(`${label} does not move the date forward (${extension.from} → ${extension.to})`);
    if (span > MAX_EXTENSION_DAYS) {
      failures.push(`${label} extends ${span} days, over the ${MAX_EXTENSION_DAYS}-day cap`);
    }
    if (previousTo && extension.from !== previousTo) {
      failures.push(`${label} starts at ${extension.from} but the previous extension ended ${previousTo}`);
    }
    previousTo = extension.to;
    slipped += Math.max(0, span);
  });
  if (previousTo && previousTo !== row.retire_by) {
    failures.push(
      `${key} retire_by=${row.retire_by} does not match its last extension (${previousTo}) — the date moved without an approval`,
    );
  }

  // A row already recorded as removed has met its obligation; keeping the date
  // is history, not a live commitment.
  if (row.status === "removed" || !today) return { failures, warnings, slipped };

  const remaining = daysBetween(today, deadline);
  if (remaining < 0) {
    failures.push(
      `${key} passed its retirement deadline ${row.retire_by} ${-remaining} days ago ` +
        `(owner ${row.owner ?? "?"}, gate ${row.retirement_gate ?? "?"}) — retire it, or append an attributed extensions entry`,
    );
  } else if (remaining <= DEADLINE_WARN_DAYS) {
    warnings.push(`${key} retires in ${remaining} days (${row.retire_by}, gate ${row.retirement_gate ?? "?"})`);
  }
  return { failures, warnings, slipped };
}
