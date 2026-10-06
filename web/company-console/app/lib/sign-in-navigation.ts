/** Only workspace and CLI authorization paths may be restored after sign-in. */
export function signInDestination(search: string): string {
  const candidate = new URLSearchParams(search).get("next") ?? "";
  const allowed = candidate.startsWith("/workspace/")
    || /^\/cli\/(authorize|device)(\?|$)/.test(candidate);
  return allowed && !candidate.startsWith("//") ? candidate : "/workspace/start";
}

export function checkEmailHref(search: string): string {
  return `/operator-login/check-email?next=${encodeURIComponent(signInDestination(search))}`;
}
