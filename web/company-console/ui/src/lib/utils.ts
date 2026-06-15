import { timeAgo } from "./timeAgo";

/** Tailwind-friendly class merge (minimal). */
export function cn(...inputs: (string | false | null | undefined)[]): string {
  return inputs.filter(Boolean).join(" ");
}

/** Paperclip `relativeTime` — alias of HSM timeAgo. */
export function relativeTime(iso: string, nowMs?: number): string {
  return timeAgo(iso, nowMs);
}

export function formatCents(cents: number): string {
  const neg = cents < 0;
  const v = Math.abs(Math.round(cents)) / 100;
  const s = v.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  return neg ? `-$${s}` : `$${s}`;
}
