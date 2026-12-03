// receipt.v1 from a Vercel Board's tasks. Spec: docs/company-os/RECEIPT_V1.md#vercel-board
//
// Mount it as a watcher on a Board you keep on your own Postgres:
//
//   import { receiptWatcher, SCHEMA_SQL } from './receipts.mjs'
//   await pool.query(SCHEMA_SQL)
//   board({ backend: postgres({ pool, blob }), watch: { receipts: { tail: TAIL, run: receiptWatcher(pool, { tenant }) } } })
//
// How a task asks for approval, in Board's own commands:
//   - the agent holds its task: `tasks block <id> "<request>" --kind awaiting_approval`.
//     The hold's reason is the exact request the person is shown.
//   - a person lifts the hold: `tasks unblock <id>`. That is the approval.
//   - the agent completes the task with the exact request it ran as the result, or fails it.
//   - a person who cancels a held task refuses it.
// `request` digests are SHA-256 of that text, so the verifier can tell a run that differs
// from what was approved.
import { receiptHash, sha256, canonical } from "../../scripts/receipt-verify.mjs";

const SYSTEM = "board";

/** Every task thread. `board.task` is the board's own label, so no caller can take a task out of view. */
export const TAIL = "--label board.task";

export const SCHEMA_SQL = `
  create table if not exists receipt_tasks (
    task text primary key,
    state jsonb not null
  );
  create table if not exists receipt_chain (
    tenant text not null,
    seq bigint not null,
    id text not null unique,
    body jsonb not null,
    primary key (tenant, seq)
  );
`;

const KINDS = { person: "human", agent: "agent" };
/** `human:` for a person as themselves, `agent:` for a profile, `service:` for a deployment or workflow. */
const who = (actor) => `${KINDS[actor.kind] ?? "service"}:${actor.id}`;
const utc = (when) => new Date(when).toISOString();

/** What a task is, from its root's labels. Read once, when it becomes a task: labels can change later. */
function declared(event) {
  const labels = event.message?.labels ?? {};
  return { action: labels.action ?? "task.run", external: labels.external === "true", hold: null };
}

/**
 * What one task event changes: the task's state afterwards (null once it ends), and the receipt
 * it ends with, if any, still without its place in the chain.
 */
export function step(before, event) {
  const { type, payload } = event;
  const state = before ?? declared(event);
  const eventHash = sha256(canonical(event));
  const base = {
    schema: "receipt.v1",
    id: `${SYSTEM}:${payload.id}:${event.cursor}`,
    system: SYSTEM,
    at: utc(event.createdAt),
    action: state.action,
    external: state.external,
  };

  switch (type) {
    case "task.blocked":
      // A new hold replaces the last one and its approval. Any other hold (needs_input, an edited
      // root) voids the request: the agent asks again.
      if (payload.kind !== "awaiting_approval")
        return { state: { ...state, hold: null }, receipt: null };
      return {
        state: {
          ...state,
          hold: {
            request: sha256(payload.reason),
            requestedBy: who(event.actor),
            approval: null,
            approvalEvent: null,
          },
        },
        receipt: null,
      };

    case "task.unblocked": {
      if (!state.hold || state.hold.approval) return { state, receipt: null };
      const approval = {
        by: who(event.actor),
        at: utc(event.createdAt),
        request: state.hold.request,
      };
      return {
        state: { ...state, hold: { ...state.hold, approval, approvalEvent: eventHash } },
        receipt: null,
      };
    }

    case "task.completed":
    case "task.failed": {
      const failed = type === "task.failed";
      const receipt = {
        ...base,
        actor: who(event.actor),
        // A failure names no request of its own, so it stands for the one that was held.
        request: failed
          ? (state.hold?.request ?? sha256(payload.reason))
          : sha256(payload.result ?? ""),
        approval: state.hold?.approval ?? null,
        outcome: failed ? "failed" : "executed",
        evidence: [eventHash, ...(state.hold?.approvalEvent ? [state.hold.approvalEvent] : [])],
      };
      // A failed task can be reopened: it keeps what it is, and asks again.
      return { state: failed ? { ...state, hold: null } : null, receipt };
    }

    case "task.canceled": {
      // A cancel refuses a request that was made. A task that never asked leaves no receipt.
      if (!state.hold) return { state: null, receipt: null };
      const receipt = {
        ...base,
        actor: state.hold.requestedBy,
        request: state.hold.request,
        approval: null,
        outcome: "refused",
        evidence: [eventHash],
      };
      return { state: null, receipt };
    }

    default:
      return { state, receipt: null };
  }
}

/** A receipt at its place in a tenant's chain, after `head` (`{ seq, hash }`, or null for the first). */
export function seal(head, tenant, receipt) {
  const body = { ...receipt, tenant, seq: head ? head.seq + 1 : 1, prev: head ? head.hash : null };
  return { ...body, hash: receiptHash(body) };
}

/**
 * A watcher's `run`. Each event is one transaction: the task's state and, when it ends, its
 * receipt. A redelivered event writes no second receipt.
 */
export function receiptWatcher(pool, { tenant }) {
  if (!tenant) throw new Error("receiptWatcher needs a tenant");
  return async ({ event }) => {
    if (!event.type.startsWith("task.")) return;
    const task = event.payload.id;
    const client = await pool.connect();
    try {
      await client.query("begin");
      // One writer at a time per chain, so seq has no gap.
      await client.query("select pg_advisory_xact_lock(hashtext($1))", [`receipt_chain:${tenant}`]);
      const { rows: stored } = await client.query(
        "select state from receipt_tasks where task = $1",
        [task],
      );
      const { state, receipt } = step(stored[0]?.state ?? null, event);

      if (receipt) {
        const { rows: seen } = await client.query("select 1 from receipt_chain where id = $1", [
          receipt.id,
        ]);
        if (seen.length === 0) {
          const { rows: last } = await client.query(
            "select seq, body->>'hash' as hash from receipt_chain where tenant = $1 order by seq desc limit 1",
            [tenant],
          );
          const sealed = seal(
            last[0] ? { seq: Number(last[0].seq), hash: last[0].hash } : null,
            tenant,
            receipt,
          );
          await client.query(
            "insert into receipt_chain (tenant, seq, id, body) values ($1, $2, $3, $4)",
            [tenant, sealed.seq, sealed.id, sealed],
          );
        }
      }

      if (state) {
        await client.query(
          "insert into receipt_tasks (task, state) values ($1, $2) on conflict (task) do update set state = excluded.state",
          [task, state],
        );
      } else {
        await client.query("delete from receipt_tasks where task = $1", [task]);
      }
      await client.query("commit");
    } catch (error) {
      await client.query("rollback");
      throw error;
    } finally {
      client.release();
    }
  };
}
