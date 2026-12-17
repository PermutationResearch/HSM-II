import { type ClassValue, clsx } from "clsx";
import { twMerge } from "tailwind-merge";

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

export function formatCents(cents: number): string {
  return `$${(cents / 100).toFixed(2)}`;
}

export function formatDate(date: Date | string): string {
  return new Date(date).toLocaleDateString("en-US", {
    month: "short",
    day: "numeric",
    year: "numeric",
  });
}

export function formatDateTime(date: Date | string): string {
  return new Date(date).toLocaleString("en-US", {
    month: "short",
    day: "numeric",
    year: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

export function relativeTime(date: Date | string): string {
  const now = Date.now();
  const then = new Date(date).getTime();
  const diffSec = Math.round((now - then) / 1000);
  if (diffSec < 60) return "just now";
  const diffMin = Math.round(diffSec / 60);
  if (diffMin < 60) return `${diffMin}m ago`;
  const diffHr = Math.round(diffMin / 60);
  if (diffHr < 24) return `${diffHr}h ago`;
  const diffDay = Math.round(diffHr / 24);
  if (diffDay < 30) return `${diffDay}d ago`;
  return formatDate(date);
}

export function formatTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return String(n);
}

export function formatUsd(usd: number): string {
  return `$${usd.toFixed(2)}`;
}

const COMPACT_UNITS = [
  { size: 1e12, suffix: "T" },
  { size: 1e9, suffix: "B" },
  { size: 1e6, suffix: "M" },
  { size: 1e3, suffix: "K" },
] as const;

const compactFraction = new Intl.NumberFormat("en-US", { maximumFractionDigits: 2 });
const wholeCents = new Intl.NumberFormat("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
const subDollar = new Intl.NumberFormat("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 4 });

/**
 * Compact money for dense tables and leaderboards (Marina style):
 * 4_540_000 -> "$4.54M", 23_110 -> "$23.11K", 1_000_000 -> "$1M", 12.5 -> "$12.50",
 * 0.0123 -> "$0.0123" (agent spend is often sub-dollar), 0.00001 -> "<$0.0001".
 * Non-finite input renders as "—" (Geist: unknown / not applicable).
 */
export function formatCompactUsd(usd: number): string {
  if (!Number.isFinite(usd)) return "—";
  const sign = usd < 0 ? "-" : "";
  const abs = Math.abs(usd);
  if (abs === 0) return "$0.00";
  if (abs < 0.0001) return `${sign}<$0.0001`;
  if (abs < 1) return `${sign}$${subDollar.format(abs)}`;
  for (let i = 0; i < COMPACT_UNITS.length; i += 1) {
    const unit = COMPACT_UNITS[i];
    if (abs < unit.size) continue;
    const scaled = Math.round((abs / unit.size) * 100) / 100;
    // 999_999 rounds to 1000K; promote it to the next unit ($1M) instead.
    const larger = COMPACT_UNITS[i - 1];
    if (scaled >= 1000 && larger) {
      return `${sign}$${compactFraction.format(Math.round((abs / larger.size) * 100) / 100)}${larger.suffix}`;
    }
    return `${sign}$${compactFraction.format(scaled)}${unit.suffix}`;
  }
  const cents = Math.round(abs * 100) / 100;
  // 999.996 rounds to $1,000.00; show it as $1K for consistency with the units above.
  if (cents >= 1000) return `${sign}$1K`;
  return `${sign}$${wholeCents.format(cents)}`;
}
