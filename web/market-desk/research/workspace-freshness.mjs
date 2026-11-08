// Identity rules in Trenches sample on a five-minute cadence. This assesses
// the last eligible observation, not the health of the underlying feed.
export function observationFreshness(product, features, latest, now) {
  const age = Number.isFinite(latest?.at) && Number.isFinite(now) && latest.at <= now ? now - latest.at : null;
  const assessed = product === 'trenches' && Array.isArray(features) && features.every(feature => !feature.transform || feature.transform === 'identity');
  if (!assessed) return { status: 'unassessed', age_seconds: age, threshold_seconds: null };
  return { status: age === null ? 'unknown' : age > 900 ? 'stale' : 'fresh', age_seconds: age, threshold_seconds: 900 };
}
