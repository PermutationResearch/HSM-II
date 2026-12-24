import { createHash, randomBytes } from "node:crypto";

/**
 * One-time operator sign-in tickets.
 *
 * The local launcher can read the operator secret file; a browser cannot. The
 * launcher trades the secret for a ticket and opens the login page on it, and
 * the page redeems the ticket for the usual HttpOnly session cookie. Being on
 * this device is proven by holding the secret, never by request headers (see
 * operator-session-policy.ts). A ticket carries no secret, works once, and
 * expires quickly, so the link left in the browser's history is dead.
 */
export const OPERATOR_TICKET_TTL_MS = 60_000;
const MAX_OUTSTANDING_TICKETS = 8;

export type OperatorTicketStore = Readonly<{
  mint(): string;
  redeem(ticket: string): boolean;
}>;

export function createOperatorTicketStore(now: () => number = Date.now): OperatorTicketStore {
  // Only digests are kept, so a memory dump holds nothing that signs in.
  const expiryByDigest = new Map<string, number>();
  const digestOf = (ticket: string) => createHash("sha256").update(ticket).digest("hex");

  return {
    mint() {
      for (const [digest, expiry] of expiryByDigest) {
        if (expiry <= now()) expiryByDigest.delete(digest);
      }
      while (expiryByDigest.size >= MAX_OUTSTANDING_TICKETS) {
        const oldest = expiryByDigest.keys().next();
        if (oldest.done) break;
        expiryByDigest.delete(oldest.value);
      }
      const ticket = randomBytes(32).toString("base64url");
      expiryByDigest.set(digestOf(ticket), now() + OPERATOR_TICKET_TTL_MS);
      return ticket;
    },
    redeem(ticket) {
      const digest = digestOf(ticket.trim());
      const expiry = expiryByDigest.get(digest);
      if (expiry === undefined) return false;
      expiryByDigest.delete(digest);
      return expiry > now();
    },
  };
}

export const operatorSessionTickets = createOperatorTicketStore();
