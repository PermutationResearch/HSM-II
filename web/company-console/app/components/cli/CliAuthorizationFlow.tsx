"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { jsonString, readJsonObjectBody } from "@/app/lib/cli-auth-contracts";
import {
  CLI_SCOPE_LABELS,
  companyRows,
  selectCompany,
  signInHref,
  stateForGrantResponse,
  stateForRow,
  type CliCompanyRow,
  type CliStateId,
} from "@/app/lib/cli-authorization-model";
import { isRecordValue, type JsonObject } from "@/app/lib/json-value";

type Mode = "loopback" | "device";

const READ_TIMEOUT_MS = 10_000;
const GRANT_TIMEOUT_MS = 20_000;
const FIXED_SCOPES = CLI_SCOPE_LABELS.map((item) => item.scope).sort();

function isFixedScopeParam(raw: string | null): boolean {
  const requested = [
    ...new Set(
      (raw ?? "")
        .split(/[ ,]+/)
        .map((item) => item.trim())
        .filter(Boolean),
    ),
  ].sort();
  return requested.length === FIXED_SCOPES.length && requested.every((scope, index) => scope === FIXED_SCOPES[index]);
}

/** The code a `verification_uri_complete` link carries, in the ABCD-EFGH form the terminal shows. */
function linkedUserCode(raw: string | null): string {
  const compact = (raw ?? "").trim().toUpperCase().replace(/-/g, "");
  return /^[A-Z0-9]{8}$/.test(compact) ? `${compact.slice(0, 4)}-${compact.slice(4)}` : "";
}

async function timedFetch(input: string, init: RequestInit, timeoutMs: number): Promise<Response> {
  return fetch(input, { ...init, cache: "no-store", signal: AbortSignal.timeout(timeoutMs) });
}

function localDate(iso: string | null): string {
  const parsed = iso ? new Date(iso) : null;
  return parsed && !Number.isNaN(parsed.getTime()) ? parsed.toLocaleDateString() : "its expiry date";
}

export default function CliAuthorizationFlow({ mode }: { mode: Mode }) {
  const query = useMemo(() => new URLSearchParams(globalThis.window?.location.search ?? ""), []);
  const [state, setState] = useState<CliStateId>("S-LOADING");
  const [rows, setRows] = useState<CliCompanyRow[]>([]);
  const [selected, setSelected] = useState<CliCompanyRow | null>(null);
  const [missing, setMissing] = useState<string | null>(null);
  const [displayName, setDisplayName] = useState("");
  const [scopeMismatch, setScopeMismatch] = useState(false);
  const linkedCode = useMemo(() => (mode === "device" ? linkedUserCode(query.get("user_code")) : ""), [mode, query]);
  const [userCode, setUserCode] = useState(linkedCode);
  const [grant, setGrant] = useState<JsonObject | null>(null);
  const [refusalCode, setRefusalCode] = useState("");
  const [reference, setReference] = useState("");
  const [attempts, setAttempts] = useState(0);
  const [requestSent, setRequestSent] = useState(false);
  const idempotencyKeys = useRef(new Map<string, string>());
  const headline = useRef<HTMLHeadingElement>(null);
  const lapsed = query.get("reason") === "lapsed";
  const loginCommand = mode === "device" ? "companyos login --device" : "companyos login";

  useEffect(() => {
    headline.current?.focus();
  }, [state]);

  const loadEligibility = useCallback(async () => {
    setState("S-LOADING");
    try {
      const session = await timedFetch("/api/human-session", {}, READ_TIMEOUT_MS);
      if (session.status === 401) {
        setState("S-SIGNIN");
        return;
      }
      if (!session.ok) {
        setState("S-NET");
        return;
      }
      const sessionBody = await readJsonObjectBody(session);
      const identity = sessionBody?.identity;
      setDisplayName(isRecordValue(identity) ? (jsonString(identity.displayName) ?? "") : "");
      const memberships = await timedFetch("/api/human-access/memberships", {}, READ_TIMEOUT_MS);
      if (memberships.status === 401) {
        setState("S-DEVICE-PROOF");
        return;
      }
      if (!memberships.ok) {
        setState("S-NET");
        return;
      }
      const projected = companyRows(await readJsonObjectBody(memberships));
      const choice = selectCompany(projected, query.get("company"));
      setRows(projected);
      setSelected(choice.selected);
      setMissing(choice.missing);
      setState(mode === "device" ? "S-CODE-ENTRY" : stateForRow(choice.selected, projected, choice.missing));
    } catch {
      setState("S-NET");
    }
  }, [mode, query]);

  useEffect(() => {
    if (mode === "loopback") {
      const valid =
        query.get("client_id") === "companyos-cli" &&
        Boolean(query.get("state")) &&
        Boolean(query.get("code_challenge")) &&
        Boolean(query.get("redirect_uri"));
      const fixed = isFixedScopeParam(query.get("scopes"));
      if (!valid || !fixed) {
        setScopeMismatch(valid && !fixed);
        setState("S-REQ-INVALID");
        return;
      }
    }
    void loadEligibility();
  }, [loadEligibility, mode, query]);

  async function reviewCode() {
    const code = userCode.trim().toUpperCase();
    try {
      const response = await timedFetch(
        `/api/cli-auth/authorize?user_code=${encodeURIComponent(code)}`,
        {},
        READ_TIMEOUT_MS,
      );
      const body = await readJsonObjectBody(response);
      if (!response.ok) {
        setState("S-REQ-INVALID");
        return;
      }
      if (body?.fixed_scope_set !== true) {
        setScopeMismatch(true);
        setState("S-REQ-INVALID");
        return;
      }
      setState(stateForRow(selected, rows, missing));
    } catch {
      setState("S-NET");
    }
  }

  function choose(companyId: string) {
    const row = rows.find((candidate) => candidate.id === companyId) ?? null;
    setSelected(row);
    setMissing(null);
    setRequestSent(false);
    if (state !== "S-CODE-ENTRY") setState(stateForRow(row, rows, null));
  }

  async function authorize() {
    if (!selected) return;
    const key = idempotencyKeys.current.get(selected.id) ?? crypto.randomUUID();
    idempotencyKeys.current.set(selected.id, key);
    setAttempts((count) => count + 1);
    setState("S-GRANTING");
    const payload =
      mode === "device"
        ? { company_id: selected.id, idempotency_key: key, user_code: userCode.trim().toUpperCase() }
        : {
            company_id: selected.id,
            idempotency_key: key,
            client_id: query.get("client_id"),
            state: query.get("state"),
            redirect_uri: query.get("redirect_uri"),
            code_challenge: query.get("code_challenge"),
            scopes: (query.get("scopes") ?? "").split(/[ ,]+/).filter(Boolean),
          };
    let response: Response;
    try {
      response = await timedFetch(
        "/api/cli-auth/authorize",
        {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify(payload),
        },
        GRANT_TIMEOUT_MS,
      );
    } catch {
      setState("S-UNKNOWN");
      return;
    }
    const body = await readJsonObjectBody(response);
    const next = stateForGrantResponse(response.status, body);
    setRefusalCode(jsonString(body?.code) ?? "");
    setReference(jsonString(body?.receipt_id) ?? jsonString(body?.request_id) ?? "");
    if (next === "S-GRANTED") {
      setGrant(body);
      setState(next);
      const redirectTo = jsonString(body?.redirect_to);
      if (mode === "loopback" && redirectTo) globalThis.window.location.assign(redirectTo);
      return;
    }
    setState(next);
  }

  async function requestAccess() {
    const locator = selected?.slug || selected?.id || missing;
    if (!locator) return;
    const response = await timedFetch(
      "/api/human-access/access-requests",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ companyLocator: locator, idempotencyKey: crypto.randomUUID() }),
      },
      READ_TIMEOUT_MS,
    ).catch(() => null);
    setRequestSent(Boolean(response?.ok));
  }

  const company = missing ?? selected?.displayName ?? "this company";
  const here = `${globalThis.window?.location.pathname ?? `/cli/${mode === "device" ? "device" : "authorize"}`}${globalThis.window?.location.search ?? ""}`;
  const eligibleOthers = rows.filter((row) => row.status === "eligible" && row.id !== selected?.id);
  const copy = copyFor(state, {
    company,
    role: selected?.role ?? "",
    code: refusalCode,
    reference,
    lapsed,
    mode,
    attempts,
    linked: Boolean(linkedCode),
  });
  const showPicker = rows.length > 1 && !["S-GRANTING", "S-GRANTED", "S-LOADING"].includes(state);
  const isError = !["S-LOADING", "S-READY", "S-GRANTING", "S-GRANTED", "S-CODE-ENTRY"].includes(state);

  return (
    <main className="mx-auto flex min-h-screen max-w-xl flex-col justify-center gap-6 px-6 py-16">
      <p className="text-sm font-medium text-muted-foreground">Company OS CLI</p>
      <section
        aria-live="polite"
        aria-busy={state === "S-LOADING" || state === "S-GRANTING"}
        role={isError ? "alert" : undefined}
      >
        <h1 ref={headline} tabIndex={-1} className="text-3xl font-semibold outline-none">
          {copy.headline}
        </h1>
        {copy.body.map((line) => (
          <p key={line} className="mt-3 text-muted-foreground">
            {line}
          </p>
        ))}
        {state === "S-READY" && displayName && (
          <p className="mt-3 text-muted-foreground">It is recorded as granted by you ({displayName}).</p>
        )}
        {state === "S-DEVICE-NOT-AUTHORIZED" && !missing && selected?.status === "pending" && (
          <p className="mt-3 text-muted-foreground">Your access request is waiting for an owner or admin.</p>
        )}
        {state === "S-REQ-INVALID" && scopeMismatch && (
          <p className="mt-3 text-muted-foreground">
            This version of <code>companyos</code> asks for a different permission set. Update it and run{" "}
            <code>companyos login</code> again.
          </p>
        )}
        {state === "S-GRANTED" && <GrantedDetails grant={grant} company={company} mode={mode} />}
      </section>

      {showPicker && (
        <label className="grid gap-2 text-sm font-medium">
          Company
          <select
            className="rounded-lg border bg-background px-3 py-2"
            value={selected?.id ?? ""}
            onChange={(event) => choose(event.target.value)}
          >
            {rows.map((row) => (
              <option key={row.id} value={row.id}>
                {row.displayName} —{" "}
                {row.status === "eligible"
                  ? "Can authorize"
                  : row.status === "role"
                    ? "Owner or admin required"
                    : "Awaiting approval"}
              </option>
            ))}
          </select>
        </label>
      )}

      {state === "S-CODE-ENTRY" && (
        <div className="grid gap-3">
          <input
            aria-label="Code shown in your terminal"
            className="rounded-lg border bg-background px-4 py-3 font-mono uppercase tracking-widest"
            value={userCode}
            onChange={(event) => setUserCode(event.target.value)}
            placeholder="ABCD-EFGH"
            maxLength={9}
          />
          <button
            type="button"
            className="rounded-lg bg-primary px-4 py-3 font-medium text-primary-foreground disabled:opacity-50"
            disabled={!/^[A-Z0-9_-]{4}-[A-Z0-9_-]{4}$/.test(userCode.trim().toUpperCase())}
            onClick={() => void reviewCode()}
          >
            Continue
          </button>
        </div>
      )}

      {(state === "S-READY" || state === "S-GRANTING") && (
        <section className="rounded-xl border p-4">
          <h2 className="font-medium">Permissions</h2>
          <ul className="mt-3 grid gap-2 text-sm">
            {CLI_SCOPE_LABELS.map((item) => (
              <li key={item.scope} className="flex justify-between gap-4">
                <span>{item.label}</span>
                <code className="text-muted-foreground">{item.scope}</code>
              </li>
            ))}
          </ul>
        </section>
      )}

      <div className="flex flex-wrap gap-3">
        {state === "S-READY" && (
          <button
            type="button"
            className="rounded-lg bg-primary px-4 py-3 font-medium text-primary-foreground"
            onClick={() => void authorize()}
          >
            Authorize CLI with this device
          </button>
        )}
        {state === "S-GRANTING" && (
          <button
            type="button"
            disabled
            className="rounded-lg bg-primary px-4 py-3 font-medium text-primary-foreground opacity-50"
          >
            Authorizing…
          </button>
        )}
        {(state === "S-SIGNIN" || state === "S-DEVICE-PROOF") && (
          <a className="rounded-lg bg-primary px-4 py-3 font-medium text-primary-foreground" href={signInHref(here)}>
            {state === "S-SIGNIN" ? "Sign in on this device" : "Sign in again"}
          </a>
        )}
        {(state === "S-DEVICE-NOT-AUTHORIZED" || state === "S-DENIED-DEVICE") &&
          (missing || selected?.status !== "pending") &&
          !requestSent && (
            <button
              type="button"
              className="rounded-lg border px-4 py-3 font-medium"
              onClick={() => void requestAccess()}
            >
              Request access
            </button>
          )}
        {requestSent && (
          <p className="text-sm text-muted-foreground">Access request sent. An owner or admin will review it.</p>
        )}
        {state === "S-NO-COMPANIES" && (
          <a className="rounded-lg border px-4 py-3 font-medium" href="/workspace/start">
            Enter invitation code or request access
          </a>
        )}
        {state === "S-FAILED" && attempts < 2 && (
          <button type="button" className="rounded-lg border px-4 py-3 font-medium" onClick={() => void authorize()}>
            Try again
          </button>
        )}
        {(state === "S-UNKNOWN" || state === "S-IN-PROGRESS") && attempts < 3 && (
          <button type="button" className="rounded-lg border px-4 py-3 font-medium" onClick={() => void authorize()}>
            Check again
          </button>
        )}
        {state === "S-NET" && (
          <button
            type="button"
            className="rounded-lg border px-4 py-3 font-medium"
            onClick={() => void loadEligibility()}
          >
            Retry
          </button>
        )}
        {(state === "S-REQ-INVALID" || state === "S-EXPIRED") && (
          <button
            type="button"
            className="rounded-lg border px-4 py-3 font-medium"
            onClick={() => void navigator.clipboard?.writeText(loginCommand)}
          >
            Copy <code>{loginCommand}</code>
          </button>
        )}
        {(state === "S-INVARIANT" || state === "S-FAILED") && reference && (
          <button
            type="button"
            className="rounded-lg border px-4 py-3 font-medium"
            onClick={() => void navigator.clipboard?.writeText(reference)}
          >
            Copy reference
          </button>
        )}
        {eligibleOthers.length > 0 &&
          ["S-ROLE", "S-DEVICE-NOT-AUTHORIZED", "S-DENIED-ROLE", "S-DENIED-MEMBERSHIP", "S-DENIED-DEVICE"].includes(
            state,
          ) && <p className="text-sm text-muted-foreground">Choose another company above to continue.</p>}
      </div>
    </main>
  );
}

function GrantedDetails({ grant, company, mode }: { grant: JsonObject | null; company: string; mode: Mode }) {
  const redirectTo = jsonString(grant?.redirect_to);
  const replaced = grant?.replaced_previous_session === true;
  return (
    <>
      <p className="mt-3 text-muted-foreground">
        {mode === "loopback"
          ? "Returning you to your terminal…"
          : "Go back to your terminal. It will finish signing in within a few seconds."}
      </p>
      <p className="mt-3 text-muted-foreground">
        Session renews automatically until {localDate(jsonString(grant?.refresh_expires_at) ?? null)}. To end it, run{" "}
        <code>companyos logout</code>.
      </p>
      {replaced && (
        <p className="mt-3 text-muted-foreground">Your previous CLI session for {company} was signed out.</p>
      )}
      {mode === "loopback" && redirectTo && (
        <a className="mt-4 inline-block rounded-lg border px-4 py-3 font-medium" href={redirectTo}>
          Return to terminal
        </a>
      )}
    </>
  );
}

type StateCopy = { headline: string; body: string[] };

type CopyContext = {
  company: string;
  role: string;
  code: string;
  reference: string;
  lapsed: boolean;
  mode: Mode;
  attempts: number;
  linked: boolean;
};

function copyFor(state: CliStateId, context: CopyContext): StateCopy {
  const { company, role, code, reference, lapsed, mode, attempts, linked } = context;
  const command = mode === "device" ? "companyos login --device" : "companyos login";
  switch (state) {
    case "S-LOADING":
      return { headline: "Checking this device", body: [] };
    case "S-CODE-ENTRY":
      return linked
        ? {
            headline: "Check that this code matches your terminal",
            body: [
              "Continue only if it is the code shown by the terminal you are signing in from. If it isn't, close this page.",
            ],
          }
        : { headline: "Enter the code from your terminal", body: [`It is shown by \`${command}\`.`] };
    case "S-REQ-INVALID":
      return {
        headline: "This sign-in link can't be used",
        body: [
          `It's incomplete, already used, or expired. Nothing was granted. Run \`${command}\` again in your terminal to get a fresh link.${code ? ` Reason: ${code}.` : ""}`,
        ],
      };
    case "S-SIGNIN":
      return {
        headline: "Sign in on this device first",
        body: [
          "CLI access is granted by a signed-in person on an authorized device. After you sign in, you'll come back here.",
        ],
      };
    case "S-DEVICE-PROOF":
      return {
        headline: "This device needs to sign in again",
        body: ["Its sign-in is out of date, so Company OS can't verify requests from it."],
      };
    case "S-DEVICE-NOT-AUTHORIZED":
    case "S-DENIED-DEVICE":
      return {
        headline: `This device isn't authorized for ${company}`,
        body: ["CLI access can only be granted from a device an owner or admin has approved for this company."],
      };
    case "S-ROLE":
      return {
        headline: "Only owners and admins can authorize the CLI",
        body: [
          `You're a ${role || "member"} in ${company}. Ask an owner or admin to run \`companyos login\` from their own device, or to change your role.`,
        ],
      };
    case "S-NO-COMPANIES":
      return {
        headline: "No companies on this device yet",
        body: [
          `This device isn't authorized for any company. Accept an invitation or request access, then run \`${command}\` again.`,
        ],
      };
    case "S-READY":
      return {
        headline: lapsed
          ? `Your CLI session ended. Authorize it again for ${company}.`
          : `Authorize the Company OS CLI for ${company}`,
        body: [
          `This creates a separate CLI session that acts for ${company}. It can't pass its access to anything else.`,
        ],
      };
    case "S-GRANTING":
      return { headline: "Authorizing…", body: ["Recording the grant in Company OS."] };
    case "S-GRANTED":
      return { headline: `CLI access granted for ${company}`, body: [] };
    case "S-DENIED-ROLE":
      return {
        headline: "Your role changed. CLI access wasn't granted.",
        body: [`${company} no longer lists you as an owner or admin. Nothing was created.`],
      };
    case "S-DENIED-MEMBERSHIP":
      return {
        headline: `Your membership in ${company} isn't active`,
        body: ["Nothing was granted. An owner or admin can restore it."],
      };
    case "S-DENIED":
      return {
        headline: "Company OS didn't allow this grant",
        body: [`Nothing was created (code ${code || "unknown"}).`],
      };
    case "S-UNAVAILABLE":
      return {
        headline: "CLI authorization isn't available on this Company OS host",
        body: [
          "This host doesn't support granting CLI access from a signed-in device yet. Nothing was granted. Your Company OS administrator can update the host.",
        ],
      };
    case "S-INVARIANT":
      return {
        headline: "Company OS refused this grant",
        body: [
          `The company's records didn't allow it, so nothing was created.${reference ? ` Share reference ${reference} with an owner or your administrator.` : ""}`,
        ],
      };
    case "S-FAILED":
      return attempts >= 2
        ? {
            headline: "Company OS couldn't record the grant",
            body: [
              `Company OS can't record grants right now. Tell your administrator${reference ? ` (reference ${reference})` : ""}.`,
            ],
          }
        : {
            headline: "Company OS couldn't record the grant",
            body: ["The request reached Company OS, but saving it failed, so nothing was created."],
          };
    case "S-IN-PROGRESS":
      return {
        headline: "Still finishing your earlier request",
        body: ["An earlier attempt from this page is still being recorded."],
      };
    case "S-UNKNOWN":
      return attempts >= 3
        ? {
            headline: "We couldn't confirm the result",
            body: [`Company OS is unreachable right now. Your terminal will time out; run \`${command}\` later.`],
          }
        : {
            headline: "We couldn't confirm the result",
            body: [
              "Company OS didn't answer in time, so we can't tell yet whether the grant was recorded. Checking again is safe: the same request can't create a second live session.",
            ],
          };
    case "S-NET":
      return {
        headline: "Can't reach Company OS",
        body: ["Nothing has been changed. Check your connection or whether Company OS is running."],
      };
    case "S-EXPIRED":
      return {
        headline: "This sign-in request timed out",
        body: [
          code === "device_code_expired"
            ? `A grant was recorded, but the terminal stopped waiting. Run \`${command}\` again. The unused session expires on its own.`
            : "Nothing was granted.",
        ],
      };
  }
}
