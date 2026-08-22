/**
 * Read a property from an evidence-preserving object without widening the
 * object's known keys into an open dictionary.
 */
export function readKnownValue<const Entries extends object>(
  entries: Entries,
  key: PropertyKey,
): Entries[keyof Entries] | undefined {
  if (!Object.hasOwn(entries, key)) return undefined;

  // SAFETY: Object.hasOwn established that key is an own key of entries.
  return entries[key as keyof Entries];
}
