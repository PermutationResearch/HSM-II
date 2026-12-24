// The Beads outbox worker's own Company OS identity (hsm-r1bi).
//
// The worker no longer borrows an owner token from a dotenv file. With the
// host executor credential it opens an enrollment request; an owner/admin
// approves the printed code in the Console (Workspace -> Governance); the
// worker then redeems the approval once for a 60-minute access token and a
// single-use rotating refresh token, kept in a private file. Access is renewed
// before it expires. A refused refresh means the enrollment was revoked: the
// credentials are dropped and a new request is opened.
//
// A break-glass principal token (HSM_BEADS_OUTBOX_EXECUTOR_PRINCIPAL_TOKEN)
// bypasses all of this for diagnostics.

import { randomUUID } from "node:crypto";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { hostname } from "node:os";
import { dirname } from "node:path";

/** The worker has no usable credential until an owner or admin approves a new request. */
export class EnrollmentRequired extends Error {
  name = "EnrollmentRequired";
}

const STORE_SCHEMA = "hsm.beads_outbox_worker_identity.v1";
// Renew while at least this much access lifetime remains, so a request never
// leaves with a token about to lapse.
const ACCESS_RENEW_MARGIN_MS = 2 * 60 * 1000;
// A lock older than any refresh round trip (15 s request timeout) is abandoned.
const STALE_LOCK_MS = 60 * 1000;

function readStore(path) {
  if (!existsSync(path)) return {};
  try {
    const parsed = JSON.parse(readFileSync(path, "utf8"));
    return parsed?.schema === STORE_SCHEMA ? parsed : {};
  } catch {
    return {};
  }
}

function writeStore(path, value) {
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
  chmodSync(dirname(path), 0o700);
  const temporary = `${path}.tmp-${process.pid}-${randomUUID()}`;
  writeFileSync(temporary, `${JSON.stringify({ ...value, schema: STORE_SCHEMA })}\n`, {
    mode: 0o600,
  });
  renameSync(temporary, path);
  chmodSync(path, 0o600);
}

// Refresh tokens are single-use: two processes refreshing from the same stored
// token race and one loses its credential. Serialize through a lock directory.
async function withLock(path, body, sleep) {
  const lock = `${path}.lock`;
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
  for (let attempt = 0; ; attempt += 1) {
    try {
      mkdirSync(lock, { mode: 0o700 });
      break;
    } catch (error) {
      if (error?.code !== "EEXIST") throw error;
      let age = 0;
      try {
        age = Date.now() - statSync(lock).mtimeMs;
      } catch {
        continue;
      }
      if (age > STALE_LOCK_MS) {
        rmSync(lock, { recursive: true, force: true });
        continue;
      }
      if (attempt > 150)
        throw new Error(`timed out waiting for the outbox worker identity lock ${lock}`);
      await sleep(100);
    }
  }
  try {
    return await body();
  } finally {
    try {
      rmdirSync(lock);
    } catch {}
  }
}

function expiresInMs(isoText, now) {
  const at = Date.parse(isoText ?? "");
  return Number.isFinite(at) ? at - now() : -Infinity;
}

function credentialsFrom(body) {
  return {
    principal: body.principal,
    access_token: body.access_token,
    access_expires_at: body.access_expires_at,
    refresh_token: body.refresh_token,
    refresh_expires_at: body.refresh_expires_at,
  };
}

/**
 * @param {object} options
 * @param {object} options.config resolved worker config (companyId, storePath, principalToken, consoleUrl)
 * @param {(config: object, path: string, init?: object) => Promise<{status: number, body: any}>} options.call
 *   executor-lane POST that never sends a principal token and returns the status instead of throwing
 * @param {(line: string) => void} [options.log]
 */
export function createWorkerIdentity({
  config,
  call,
  log = (line) => process.stderr.write(`${line}\n`),
  now = Date.now,
  sleep = (ms) => new Promise((done) => setTimeout(done, ms)),
}) {
  const base = `/api/company/companies/${encodeURIComponent(config.companyId)}/beads/outbox/enrollment`;
  const path = config.storePath;

  async function openRequest() {
    const response = await call(config, `${base}/request`, {
      host_label: (config.hostLabel || hostname() || "outbox-worker").slice(0, 128),
    });
    if (response.status !== 201) {
      throw new Error(
        `outbox worker enrollment request returned HTTP ${response.status}: ${response.body?.error ?? ""}`,
      );
    }
    const pending = {
      enrollment_id: response.body.enrollment_id,
      device_code: response.body.device_code,
      user_code: response.body.user_code,
      expires_at: response.body.expires_at,
    };
    writeStore(path, { pending });
    log(
      `company-os-beads-outbox-worker: enrollment required. Approve code ${pending.user_code} in Company OS ` +
        `→ ${config.consoleUrl}${response.body.approve_path ?? "/workspace/governance"} (expires ${pending.expires_at}).`,
    );
    return { state: "enrollment_pending", user_code: pending.user_code };
  }

  async function redeem(pending) {
    const response = await call(config, `${base}/redeem`, { device_code: pending.device_code });
    if (response.status === 200 && response.body?.status === "issued") {
      writeStore(path, { credentials: credentialsFrom(response.body) });
      log(`company-os-beads-outbox-worker: enrolled as ${response.body.principal}.`);
      return { state: "enrolled" };
    }
    if (response.status === 202)
      return { state: "enrollment_pending", user_code: pending.user_code };
    // Expired, superseded, or already redeemed elsewhere: start over.
    return openRequest();
  }

  async function renew(store) {
    const response = await call(config, `${base}/refresh`, {
      refresh_token: store.credentials.refresh_token,
    });
    if (response.status === 200) {
      writeStore(path, { credentials: credentialsFrom(response.body) });
      return response.body.access_token;
    }
    if (response.status === 401 || response.status === 403) {
      writeStore(path, {});
      log(
        "company-os-beads-outbox-worker: ALARM enrollment revoked or expired " +
          `(${response.body?.code ?? `HTTP ${response.status}`}); requesting a new enrollment.`,
      );
      return null;
    }
    throw new Error(
      `outbox worker refresh returned HTTP ${response.status}: ${response.body?.error ?? ""}`,
    );
  }

  // A live access token, renewed under the lock when it is about to lapse or
  // when the store still holds the `rejected` one; null when re-enrollment is
  // needed. A refresh revokes every live access token of the worker, so a
  // process whose rejected token was already replaced must use the newer one.
  async function accessToken({ rejected = null } = {}) {
    if (config.principalToken) return config.principalToken;
    return withLock(
      path,
      async () => {
        const store = readStore(path);
        if (!store.credentials) return null;
        const { access_token: stored, access_expires_at: expiresAt } = store.credentials;
        if (stored !== rejected && expiresInMs(expiresAt, now) > ACCESS_RENEW_MARGIN_MS)
          return stored;
        return renew(store);
      },
      sleep,
    );
  }

  return {
    accessToken,

    /** Runs `send(token)`, renewing the token once when the host answers 401. */
    async withAccess(send) {
      for (let rejected = null; ;) {
        const token = await accessToken({ rejected });
        if (!token) throw new EnrollmentRequired("outbox worker enrollment required");
        try {
          return await send(token);
        } catch (error) {
          if (error?.status !== 401 || rejected || config.principalToken) throw error;
          rejected = token;
        }
      }
    },

    /** Resolves the worker's standing: `enrolled`, or `enrollment_pending` with the code to approve. */
    async ensure() {
      if (config.principalToken) return { state: "enrolled" };
      return withLock(
        path,
        async () => {
          const store = readStore(path);
          if (store.credentials && expiresInMs(store.credentials.refresh_expires_at, now) > 0) {
            return { state: "enrolled" };
          }
          if (store.pending && expiresInMs(store.pending.expires_at, now) > 0)
            return redeem(store.pending);
          return openRequest();
        },
        sleep,
      );
    },
  };
}
