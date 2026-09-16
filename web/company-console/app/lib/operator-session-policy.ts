export type OperatorSessionEnvironment = Readonly<{
  NODE_ENV?: string;
  OPERATOR_SECRET?: string;
  HSM_OPERATOR_LOCAL_LOGIN?: string;
  HSM_OPERATOR_AUTH_OPEN?: string;
}>;

/**
 * Local-device mode is only a convenience alias for the already-open
 * development configuration. It must never mint a session for a configured
 * operator secret: HTTP host and forwarding headers cannot prove TCP-peer
 * locality inside a Next.js route.
 */
export function localDeviceLoginAvailable(env: OperatorSessionEnvironment): boolean {
  return (
    env.NODE_ENV !== "production" &&
    env.HSM_OPERATOR_LOCAL_LOGIN !== "0" &&
    !(env.OPERATOR_SECRET ?? "").trim() &&
    // Must match auth.ts: with no secret, routes only open on this explicit opt-in,
    // so the login page must not report a session the routes will refuse.
    (env.HSM_OPERATOR_AUTH_OPEN ?? "").trim() === "1"
  );
}
