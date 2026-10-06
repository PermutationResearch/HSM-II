const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

// Terminal grants live 60 minutes (src/company_os/agent_runs.rs), and the host
// reconciles a terminal run as orphaned 30 minutes after its newest grant
// expires. Renewing every 20 minutes keeps a live session well inside both.
export const TERMINAL_GRANT_RENEW_MS = 20 * 60 * 1000;
// Renew once more before settlement when the held grant is this close to expiry.
const SETTLEMENT_RENEW_MARGIN_SECONDS = 5 * 60;

export function checkedTerminalGrant(value, { companyId, modelId, cwd }) {
  const runId = value?.run?.id;
  const signed = value?.run_capability_grant;
  const claims = signed?.claims;
  if (!UUID.test(runId ?? "") || !UUID.test(claims?.grant_id ?? "")
      || !signed?.payload || !signed?.signature
      || claims.company_id !== companyId || claims.run_id !== runId
      || claims.provider !== "omp" || claims.model !== modelId
      || claims.delegable !== false || claims.workspace_roots?.length !== 1
      || claims.workspace_roots[0] !== cwd || !claims.scopes?.includes("company_os:tasks")) {
    throw new Error("The host did not return a matching signed terminal run grant.");
  }
  return { runId, signed, claims };
}

// An idempotent admission retry is the host's only renewal path: it reissues a
// grant for the same still-running run and refuses one that already settled.
export async function renewTerminalGrant(client, admission, grant) {
  const value = await client.post(
    `/api/company/companies/${encodeURIComponent(admission.companyId)}/agent-runs`,
    { external_run_id: admission.externalRunId, external_system: "companyos-terminal" },
  );
  if (value?.idempotent !== true || value?.run?.id !== grant.runId) {
    throw new Error(`Host did not renew the grant for OMP run ${grant.runId}.`);
  }
  return checkedTerminalGrant(value, admission);
}

// Keep the newest grant while the provider runs. Renewal never throws into the
// session: the TUI owns the terminal, so failures are kept for the exit report.
export function keepTerminalGrantFresh(renew, initial, intervalMs = TERMINAL_GRANT_RENEW_MS) {
  let latest = initial;
  let lastError = null;
  let inFlight = Promise.resolve();
  const timer = setInterval(() => {
    inFlight = renew(latest).then((next) => {
      latest = next;
      lastError = null;
    }, (error) => {
      lastError = error;
    });
  }, intervalMs);
  timer.unref?.();
  return {
    latest: () => latest,
    lastError: () => lastError,
    async stop() {
      clearInterval(timer);
      await inFlight;
    },
  };
}

export async function grantForSettlement(renew, grant, nowSeconds = Date.now() / 1000) {
  const expiresAt = grant.claims?.expires_at_unix;
  if (typeof expiresAt === "number" && expiresAt - nowSeconds > SETTLEMENT_RENEW_MARGIN_SECONDS) {
    return grant;
  }
  return renew(grant);
}

export async function finishTerminalRun(client, grant, status) {
  const path = `/api/company/companies/${encodeURIComponent(grant.claims.company_id)}/agent-runs/${grant.runId}/capability-actions/finish`;
  const value = await client.post(path, {
    schema: "hsm.company_os.run_capability_finish.v1",
    grant_payload: grant.signed.payload,
    grant_signature: grant.signed.signature,
    outcome: status === 0 ? "success" : "error",
    summary: status === 0 ? "OMP terminal session completed" : "OMP terminal session exited with an error",
  }, {
    principalCompanyId: grant.claims.company_id,
    headers: {
      "x-hsm-run-capability-grant": grant.signed.payload,
      "x-hsm-run-capability-signature": grant.signed.signature,
    },
  });
  if (!value || value.run_id !== grant.runId || !UUID.test(value.receipt_event_id ?? "")) {
    throw new Error(`Host response did not include a settlement receipt for OMP run ${grant.runId}.`);
  }
  return value;
}
