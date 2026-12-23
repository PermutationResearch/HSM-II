const split = (path) =>
  path
    .replace(/(.)\/$/, "$1")
    .split("/")
    .slice(1);
const named = (part) => part.startsWith(":");

function compare(a, b) {
  for (let i = 0; i < Math.min(a.parts.length, b.parts.length); i++) {
    const order = named(a.parts[i]) - named(b.parts[i]);
    if (order) return order;
  }
  return 0;
}

export function router(routes) {
  const table = Object.entries(routes)
    .map(([pattern, handler]) => ({ parts: split(pattern), handler }))
    .sort(compare);
  return function match(url) {
    const parts = split(url.split(/[?#]/)[0]);
    for (const route of table) {
      if (route.parts.length !== parts.length) continue;
      const params = {};
      const fits = route.parts.every((part, i) => {
        if (!named(part)) return part === parts[i];
        params[part.slice(1)] = parts[i];
        return parts[i] !== "";
      });
      if (!fits) continue;
      try {
        for (const name in params) params[name] = decodeURIComponent(params[name]);
      } catch {
        return null;
      }
      return { handler: route.handler, params };
    }
    return null;
  };
}
