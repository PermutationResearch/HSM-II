const split = (path) => path.split("/").slice(1);

export function router(routes) {
  const table = Object.entries(routes).map(([pattern, handler]) => ({
    parts: split(pattern),
    handler,
  }));
  return function match(url) {
    const parts = split(url.split("?")[0]);
    for (const route of table) {
      if (route.parts.length !== parts.length) continue;
      const params = {};
      const fits = route.parts.every((part, i) => {
        if (!part.startsWith(":")) return part === parts[i];
        params[part.slice(1)] = parts[i];
        return true;
      });
      if (fits) return { handler: route.handler, params };
    }
    return null;
  };
}
