export function workspaceNavActive(pathname: string | null, href: string): boolean {
  if (!pathname) return false;
  if (pathname === href) return true;
  if (href === "/workspace/dashboard") return false;
  if (href === "/workspace/issues") {
    return ["/workspace/issues", "/workspace/my-work", "/workspace/approvals", "/workspace/beads"]
      .some((route) => pathname === route || pathname.startsWith(`${route}/`));
  }
  if (href === "/workspace/quality") {
    return ["/workspace/quality", "/workspace/learn", "/workspace/runs", "/workspace/trace", "/workspace/papercuts"]
      .some((route) => pathname === route || pathname.startsWith(`${route}/`)) ||
      /^\/workspace\/companies\/[^/]+\/runs(?:\/|$)/i.test(pathname);
  }
  if (href === "/workspace/operate") {
    if (!pathname.startsWith("/workspace/")) return false;
    const excluded = ["/workspace/start", "/workspace/dashboard", "/workspace/issues", "/workspace/my-work", "/workspace/approvals", "/workspace/beads", "/workspace/quality", "/workspace/learn", "/workspace/runs", "/workspace/trace", "/workspace/papercuts", "/workspace/agents", "/workspace/credentials"]
      .some((route) => pathname === route || pathname.startsWith(`${route}/`));
    return !excluded && !/^\/workspace\/companies\/[^/]+\/(?:runs|agents|workflows)(?:\/|$)/i.test(pathname);
  }
  if (href === "/workspace/agents" && (/^\/workspace\/agents(\/|$)/i.test(pathname) || /^\/workspace\/companies\/[^/]+\/agents(?:\/|$)/i.test(pathname))) return true;
  return pathname.startsWith(href + "/");
}
