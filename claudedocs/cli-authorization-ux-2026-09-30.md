# Company OS CLI authorization UX (device-session owner/admin path)

Date: 2026-09-30 · Status: **FROZEN** (review approved 2026-09-30). The spec is §7 Decisions plus the contract table against `9a112159`; scopes, revoke semantics, and legacy fallback are not reopened. Implementation is held behind the §7 merge gates. Host route committed on `fix/cli-human-grants` at `9a112159` (unmerged; Rust handler and its tests **not yet compiled or run**). Console/CLI side not yet implemented. · Scope: `/cli/authorize`, `/cli/device`, their Next API routes, and the `companyos login` preflight.

This design reflects the fixed authority model. The five policy questions it raised were decided in the 2026-09-30 review and are recorded in §7. The rest of this document is written against those decisions.

---

## 0. What the code does today (evidence)

| Fact | Evidence |
|---|---|
| **The host grant endpoint does not exist at HEAD `297c1d08`.** `human_access::router()` registers 10 routes, and none is `…/human-access/cli-grants`. It is now committed on `fix/cli-human-grants` at `9a112159` (migration `20260930060000__human_cli_session_grants.sql` + `issue_cli_grant` + `tests/human_cli_session_grants.rs`), not merged. The migration was replayed with psql; the handler and tests have not been compiled. §7 records the committed contract. | `src/company_os/human_access/mod.rs:106-148` |
| The Console provisions CLI grants by chaining the strict routes the model forbids: `POST …/agents` (worker), then 7 × `POST …/work-packages/delegations`, then 2 × `POST …/work-packages/principal-tokens`, all using the **legacy `hsm_principal_token` cookie**. | `web/company-console/app/lib/cli-auth-provision.ts:47-98`, `app/api/cli-auth/authorize/route.ts:45-48` |
| Both CLI pages call `PATCH /api/governance-session` before they authorize. That route needs a **stored legacy principal binding on this PC** and otherwise returns 409 "This company has no verified principal binding on this PC. Activate its principal session first." A human with only a device session is stuck at this point, so this is the circle the brief describes. | `app/cli/authorize/page.tsx:40`, `app/cli/device/page.tsx:55`, `app/api/governance-session/route.ts:151-164` |
| The pages gate on `/api/operator-session` (the deployment gate), not on the human device session. | `app/cli/authorize/page.tsx:22-23` |
| The authorize response sends the worker's internal name (`principal: companyos-cli-…`) to the browser. | `app/api/cli-auth/authorize/route.ts:58,70` |
| Every failure turns into HTTP 400 with the raw `error.message`, so policy denials, host 5xx and bad requests look the same to the page. | `app/api/cli-auth/authorize/route.ts:71-73`, `cli-auth-provision.ts:34-37` |
| The device-session memberships projection already has what eligibility needs. It returns only companies where this device has an **active authorization** and the membership is **active**, with `role` (`owner/admin/member/viewer`), plus pending access requests. | `human_access/mod.rs:435-508`, migration `20260831030000__human_company_membership_device_authorization.sql:53-54` |
| Human-access errors already have stable codes: `device_proof_required/invalid/expired` (401), `device_proof_replayed` (409), `device_inactive` (401), `device_not_authorized` (403), `owner_approval_required` (403). The cli-grants path (`9a112159`) can return only the `device_proof_*`, `device_inactive`, and `device_not_authorized` codes from this list: `owner_approval_required` is raised by `adopt_owner_device` / `authenticated_company_admin`, which this flow never calls. | `human_access/mod.rs` (`error(...)` call sites) |
| The CLI grant status and revoke calls (`/api/company/cli-auth/session`, `/revoke`) are keyed by the **refresh token, which only the CLI holds**. The browser has no way to see whether a CLI grant is live. | `src/company_os/cli_auth.rs:104-138,225+` |
| `companyos login` always opens the browser. It never calls `status()` first. | `services/company-os-mcp-server/src/cli-auth.ts:341-360,458` |

**Consequence for the UX:** until the host route ships, the only honest thing the page can show for an eligible human is "not available on this host". The legacy provisioning chain must be **removed**, not kept as a fallback. Keeping it would create dual authority, and it retries strict routes with a human credential.

---

## 1. Wireflow

The same state machine serves both entries. `/cli/authorize` is the loopback + PKCE flow. `/cli/device` is the device-code flow, which adds a code-entry step first.

```mermaid
flowchart TD
  T[companyos login] -->|preflight: POST /api/cli-auth/session with stored refresh| P{CLI binding live?}
  P -- yes, same company --> D1[CLI prints status, no browser. Flow D]
  P -- 401/403 lapsed, or none --> O[open /cli/authorize?client_id&state&code_challenge&scopes&company]

  O --> V{Request valid? client_id, state, loopback redirect, challenge, scopes}
  V -- no --> X1[S-REQ-INVALID: restart from terminal]
  V -- yes --> H{Device session? GET /api/human-session}
  H -- 401 / no device --> X2[S-SIGNIN: sign in on this device, return here with params intact]
  H -- yes --> M[GET /api/human-access/memberships]
  M -- fails --> X3[S-NET or S-DEVICE-PROOF]
  M -- ok --> E{Selected company row}
  E -- absent / pending request --> B2[S-DEVICE-NOT-AUTHORIZED]
  E -- role member|viewer --> B1[S-ROLE: no grant CTA]
  E -- role owner|admin --> R[S-READY: Authorize CLI with this device]

  R -->|click, one POST| BR[/POST /api/cli-auth/authorize → company-access-broker, signed device proof/]
  BR -->|POST …/human-access/cli-grants, single host txn| HOST{Host result}
  HOST -- 2xx committed --> OK[S-GRANTED → browser: loopback redirect with one-time code, device flow: 'return to terminal']
  HOST -- 403 policy code --> DEN[S-DENIED-*: specific, no retry]
  HOST -- 401 device proof --> X2b[S-DEVICE-PROOF: sign in again]
  HOST -- 404/405 route absent --> NA[S-UNAVAILABLE: no retry]
  HOST -- 409 invariant/resolver --> INV[S-INVARIANT: no retry, receipt ref]
  HOST -- 5xx / timeout / broker unreachable --> AMB[S-UNKNOWN: outcome not confirmed, one idempotent retry]
  AMB -->|retry with SAME idempotency key| BR
```

Rules the diagram encodes:

1. **The browser makes one mutation, to its own origin: `POST /api/cli-auth/authorize`.** That Next route calls only the broker, and the broker calls only `…/human-access/cli-grants`. The route never calls `/agents`, `/delegations`, `/principal-tokens`, or `PATCH /api/governance-session`.
2. **Eligibility comes from the memberships projection before any CTA renders.** A cookie alone establishes nothing.
3. **Success exists only after a host 2xx response that carries a committed receipt id.** A redirect or "connected" copy is never optimistic.
4. **Grant material stays server-side.** The host returns credentials to the broker. The broker holds them under a one-time, PKCE-bound code (existing `cli-auth-broker.ts:72-90`) or a device code (`:109-127`). The browser only ever receives `redirect_to` (loopback URL + code) or `{ ok: true }`.

---

## 2. States and copy (A–D)

Copy style: plain sentences that describe the situation without blaming the person, plus one real next action. There is no "please try again" unless a retry can actually succeed.

### Pre-grant states

| State id | Trigger (evidence) | Headline | Body | Actions |
|---|---|---|---|---|
| `S-LOADING` | Page mount | Checking this device | *(none; skeleton for company row + scope list)* | None. Button not rendered. |
| `S-REQ-INVALID` | Missing/invalid `client_id`, `state`, `code_challenge`, loopback redirect, or unknown scope. Device flow: code unknown/expired (404). | This sign-in link can't be used | It's incomplete, already used, or expired. Nothing was granted. Run `companyos login` again in your terminal to get a fresh link. | Copy command (`companyos login` / `companyos login --device`). |
| `S-SIGNIN` | `GET /api/human-session` → 401 | Sign in on this device first | CLI access is granted by a signed-in person on an authorized device. After you sign in, you'll come back here. | **Sign in on this device** → device sign-in, `return_to` = this path + original non-secret query. |
| `S-DEVICE-PROOF` | `device_proof_required/invalid/expired` (401), `device_proof_replayed` (409), `device_inactive` (401) | This device needs to sign in again | Its sign-in is out of date, so Company OS can't verify requests from it. | **Sign in again** (same `return_to`). |
| `S-DEVICE-NOT-AUTHORIZED` (B) | Company absent from projection, or present only in `pending[]`, or host `device_not_authorized` (403) | This device isn't authorized for *{Company}* | CLI access can only be granted from a device an owner or admin has approved for this company. *(If pending:)* Your access request is waiting for an owner or admin. | **Request access** (existing `/api/human-access/access-requests`), shown only if no request is pending. **Choose another company** if others are eligible. |
| `S-ROLE` (B) | Projection row `role ∈ {member, viewer}` | Only owners and admins can authorize the CLI | You're a *{role}* in *{Company}*. Ask an owner or admin to run `companyos login` from their own device, or to change your role. | **Choose another company** (if any eligible). No grant button. |
| `S-NO-COMPANIES` (B) | Projection returns `companies: []` | No companies on this device yet | This device isn't authorized for any company. Accept an invitation or request access, then run `companyos login` again. | **Enter invitation code**, **Request access** (existing routes). |
| `S-READY` (A) | Row `role ∈ {owner, admin}` and request valid | Authorize the Company OS CLI for *{Company}* | This creates a separate CLI session that acts for *{Company}* and is recorded as granted by **you (*{display name}*)**. It can't pass its access to anything else. | Primary: **Authorize CLI with this device**. Secondary: **Cancel** (closes; the CLI times out on its own). |
| `S-GRANTING` | POST in flight | Authorizing… | Recording the grant in Company OS. | Button disabled with a spinner. No auto-retry. Hard client timeout 20 s → `S-UNKNOWN`. |

`S-READY` lists the permissions as a **fixed, non-editable list** in plain language, with the raw scope as secondary mono text. Per decision #1, the grant is always exactly these 7. The Next route never forwards a client scope list. If the CLI's `scopes` query param is present and is not exactly this set, the page shows `S-REQ-INVALID` with the extra line "This version of `companyos` asks for a different permission set. Update it and run `companyos login` again."

| Plain | Scope |
|---|---|
| Tasks | `company_os:tasks` |
| Memory | `company_os:memory` |
| Customers | `company_os:customers` |
| Connectors | `company_os:connectors` |
| Tools | `company_os:tools` |
| Workspace files | `company_os:workspace_files` |
| Validation | `company_os:validation` |

### Outcome states

| State id | Trigger | Headline | Body | Actions |
|---|---|---|---|---|
| `S-GRANTED` (A) | Host 201 with `receipt_id` | CLI access granted for *{Company}* | Loopback: "Returning you to your terminal…" then auto-redirect. Device: "Go back to your terminal. It will finish signing in within a few seconds." Always: "Session renews automatically until *{refresh_expires_at, local date}*. To end it, run `companyos logout`." Only when `replaced_sessions > 0` **and** `replayed` is false (decision #2): "Your previous CLI session for *{Company}* was signed out." A replay re-issues under the same key and counts its own earlier attempt as replaced, so that line must not show for a replay. | Loopback: **Return to terminal** (fallback link if auto-redirect is blocked). Device: none. |
| `S-DENIED-ROLE` | Host 403 `not_owner_admin` (race: role changed after projection) | Your role changed. CLI access wasn't granted. | *{Company}* no longer lists you as an owner or admin. Nothing was created. | Same exits as `S-ROLE`. **No retry.** |
| `S-DENIED-MEMBERSHIP` | Host 403 `membership_inactive` | Your membership in *{Company}* isn't active | Nothing was granted. An owner or admin can restore it. | **Choose another company**. **No retry.** |
| `S-DENIED-DEVICE` | Host 403 `device_not_authorized` | Same copy as `S-DEVICE-NOT-AUTHORIZED` | | Same exits. **No retry.** |
| `S-DENIED` (C) | Host 403 `grant_refused` (the issue routine's own re-check fired), or any unknown 403 code | Company OS didn't allow this grant | Nothing was created. Share code *{code}* with an owner or your administrator. | **Copy reference**. **No retry.** |
| `S-STALE` (C) | Host 409 `idempotency_key_conflict` (this page's key was already used from a different device sign-in, e.g. the person re-signed-in without a reload) | This page is out of date | You signed in again since this page opened. Nothing new was granted from this page. | **Start over** (reloads, which makes a new key; safe, because a new grant replaces any earlier CLI session). |
| `S-CLIENT-MISMATCH` (C) | Host 400 `invalid_request` or `cli_scopes_not_accepted` | This Console sent a request Company OS doesn't accept | Nothing was granted. The Console and the Company OS host are out of step; your administrator needs to update them. | **Copy details** (code only). **No retry.** Also a test failure: the Next route must never produce either code. |
| `S-COMPANY-GONE` (C) | Host 404 with a JSON `error` body and no `code` (`verify_company`: the company id is unknown to the host, e.g. removed after the projection loaded) | Company OS can't find *{Company}* | Nothing was granted. It may have been removed since this page loaded. | **Choose another company** (if any eligible). **No retry.** |
| `S-UNAVAILABLE` (C) | Host 503 `cli_grants_unavailable` (host has no company database), or an **empty-body** 404 / a 405 on `…/cli-grants` (route not registered: older host; the company router has no fallback handler, so an unknown route returns axum's empty 404) | CLI authorization isn't available on this Company OS host | This host doesn't support granting CLI access from a signed-in device yet. Nothing was granted. Your Company OS administrator can update the host. | **Copy details** (host version + route status only). **No retry.** |
| `S-INVARIANT` (C) | Host 409 other than `conflict_retry`, or grant refused by a ledger invariant | Company OS refused this grant | The company's records didn't allow it, so nothing was created. Share reference *{receipt_id or request_id}* with an owner or your administrator. | **Copy reference**. **No retry.** |
| `S-FAILED` (C) | Host `grant_failed` (transaction rolled back, response received), or a 500 with no `code` (the shared `db_err` in `verify_company` / device-proof verification: `{"error":"Internal database error"}`, no `request_id`; the reference line is omitted when there is none) | Company OS couldn't record the grant | The request reached Company OS, but saving it failed, so nothing was created. | **Try again** once, with the same idempotency key. After a second `grant_failed`: "Company OS can't record grants right now. Tell your administrator (reference *{request_id}*)." The host returns `request_id` and logs the database error under it; no SQL text reaches the Console. |
| `S-IN-PROGRESS` (C) | Host 409 `conflict_retry` (same idempotency key still processing) | Still finishing your earlier request | An earlier attempt from this page is still being recorded. | **Check again** (same key). No new key is generated. |
| `S-UNKNOWN` (C) | Broker timeout or network failure **after** the POST was sent (no host response) | We couldn't confirm the result | Company OS didn't answer in time, so we can't tell yet whether the grant was recorded. Checking again is safe: the same request can't create a second live session. | **Check again** (re-POST with the **same idempotency key**). After 2 failures: "Company OS is unreachable right now. Your terminal will time out; run `companyos login` later." |
| `S-NET` (C) | Network/broker failure **before** any mutation (projection or session read) | Can't reach Company OS | Nothing has been changed. Check your connection or whether Company OS is running. | **Retry**, which re-runs the read-only checks and is always safe. |
| `S-EXPIRED` | Browser code/device code expired between READY and click (`cli-auth-broker.ts:76` 5 min, `:97` 10 min) | This sign-in request timed out | *(If grant committed:)* A grant was recorded, but the terminal stopped waiting. Run `companyos login` again: the new grant signs this unused session out in the same step. *(If you don't, it ends at its expiry or when this device's authorization ends.)* *(If not:)* Nothing was granted. | Copy `companyos login`. |

**No zombie sessions (why the `S-EXPIRED` copy is true).** Every grant goes through `company_human_cli_session_issue`, which calls `company_human_cli_sessions_lapse(company, membership, NULL, 'cli_session_replaced')` before issuing. With a NULL device authorization, that revokes the delegations and tokens of **every** human-rooted `companyos-cli-*` worker for that membership and company, whatever the key or device (migration lines 123-167). So a plain `login` after a lapse, `login --force`, and recovery from `S-EXPIRED` all leave exactly one live session, even when the earlier session's refresh has not lapsed. A `login` without `--force` while `status()` is live grants nothing (Flow D), so it can't create a second session either.

### Flow D (already-valid grant)

The browser **can't** see the CLI's refresh token, so it can't truthfully say "you're already connected". Flow D therefore sits in the CLI, where the evidence lives:

- `companyos login` preflight: when a credential is stored for the same console and company, call `status()` (`/api/cli-auth/session`) first.
  - `authenticated: true`: print `Already signed in to {company_slug} until {refresh_expires_at}. Use 'companyos logout' to end this session, or 'companyos login --force' to replace it.` Don't open the browser.
  - `401` "invalid, expired, or revoked" or `403` "no active delegated scopes": print `Your CLI session for {company_slug} has ended. Opening the browser to authorize again…`, then open `/cli/authorize?…&reason=lapsed`.
- `reason=lapsed` is a **display hint only**. It changes the headline in `S-READY` to "Your CLI session ended. Authorize it again for *{Company}*." It is never an authority input.
- **Revoke and rotate:** rotation already happens on every refresh (`cli_auth.rs:140-223`). Revoke exists only as `companyos logout` (refresh-token-keyed). Re-authorizing (`--force`, or a fresh `login` after a lapse) revokes the previous CLI session for the same membership and company in the grant transaction (decision #2), so there is never more than one live session per person per company. The browser page shows **no** revoke or rotate buttons, because browser list/revoke is out of scope for this change (decision #3) and needs its own host route and audit model.

---

## 3. Component behavior

**Data sources (read-only, before any CTA):** `GET /api/human-session`, then `GET /api/human-access/memberships`. Neither route mints anything. The page does **not** call `/api/operator-session`, `/api/company/companies`, or `/api/governance-session`.

| Aspect | Behavior |
|---|---|
| Loading | Skeleton rows. The primary button is **not rendered** (not merely disabled) until eligibility resolves, so an ineligible person never sees a live CTA. |
| Empty | `S-NO-COMPANIES` (projection empty). This is distinct from `S-NET`. |
| Company picker | Lists all projection rows. Each row gets a status chip: *Can authorize* (owner/admin), *Owner or admin required* (member/viewer), *Awaiting approval* (pending). Default selection is the `company` query param if it is eligible, else the first eligible row, else the first row (which shows its blocked state). A mismatch between `?company=` and the rows is **not** an error. If the requested company isn't listed, the page shows `S-DEVICE-NOT-AUTHORIZED` for it by name. |
| Grant button | Rendered only in `S-READY`. On click: use the `idempotency_key` for **(page load, company id)**. Keys live in an in-memory map keyed by company id, created on first click for that company. Switching company never reuses another company's key; switching back reuses that company's own key (same page load). A reload starts a fresh map. Keys are never persisted. Disable the button and send one POST. No auto-retry and no polling. |
| Error rendering | One `role="alert"` region. Headline and body come from the state table, keyed by the host **`code`** field and never by the host's `error` string. Known codes (exactly what the `9a112159` grant path can return): `not_owner_admin`, `device_not_authorized`, `membership_inactive`, `cli_grants_unavailable`, `grant_failed`, `conflict_retry`, `idempotency_key_conflict`, `grant_refused`, `invalid_request`, `cli_scopes_not_accepted`, and the `device_proof_*` / `device_inactive` family. Responses without a `code`: empty-body 404 or 405 → `S-UNAVAILABLE`; 404 with a JSON `error` body → `S-COMPANY-GONE`; 500 → `S-FAILED` (no reference). Unknown codes map by HTTP class: 401 → `S-DEVICE-PROOF`, 403 → `S-DENIED`, 409 → `S-INVARIANT`, 5xx → `S-FAILED`, no response → `S-UNKNOWN`. The UI never maps a code the handler does not return. |
| Next route response shape | `POST /api/cli-auth/authorize` returns `{ state: "granted", company: {id, display_name}, scopes, refresh_expires_at, receipt_id, replaced_previous, redirect_to? }` (`replaced_previous` = `replaced_sessions > 0 && !replayed`) or `{ state: "<state-id>", code, receipt_id?, request_id? }`. The host 201 also carries `principal`, `session_id`, `granted_by` (the raw `human-membership:` id), `access_token`, `refresh_token`, `original_receipt_id`; the broker builds the browser response from an **allowlist**, so none of those pass through, and neither does upstream `error` text. |
| Focus / a11y | Focus moves to the state headline on every state change. The spinner has `aria-busy`. Status is never conveyed by color alone. |
| Timeouts | Read calls: 10 s → `S-NET`. Grant POST: 20 s → `S-UNKNOWN`. |
| Storage | `sessionStorage` may hold the last displayed state id + company id to survive the device sign-in bounce. It never holds codes, tokens, or principal ids, and success is never read from storage. |
| Device sign-in bounce | `return_to` carries the original query (`client_id`, `state`, `code_challenge`, `scopes`, `company`, `reason`). All of it is non-secret by PKCE design. |

---

## 4. Never shown (DOM, URL, logs, analytics, toasts, test fixtures)

- Access tokens, refresh tokens, and any `hsmp_*` principal credential. That includes the short-lived human credential that `company-access-broker.ts:companyCredential` caches server-side.
- The worker's internal name (`companyos-cli-<hex>`), its agent `session_id`, delegation ids, and token ids.
- The raw `human-membership:<uuid>` principal string. Attribution appears as the person's **display name**.
- Device key material, device proof headers, nonces, and signatures.
- Upstream `detail` strings and stack traces. The page shows state copy, and the only extra text is the host's `code` plus a `receipt_id` / request id for support.
- **Allowed exception:** the loopback redirect URL carries a one-time authorization `code` (5 min, single-use, PKCE-bound, `cli-auth-broker.ts:72-90`). It's useless without the verifier, which only the CLI holds (RFC 8252 / 7636). It never appears in page text, and it is never logged by the Next route.

---

## 5. Required changes (implementation, not done)

1. **Host (Rust), lands first:** add `POST /api/company/companies/:company_id/human-access/cli-grants`. It takes a device-signed request with **no scope list** (or one that must equal the fixed 7) and runs one transaction that:
   - checks owner/admin + active membership + active device authorization;
   - **revokes any previous live CLI session for that membership and company**;
   - creates the `companyos-cli-*` worker, attaches the fixed 7 non-redelegable scopes, and issues access + refresh;
   - writes a governance receipt (`requester` = `human-membership:<uuid>`) and returns its id.

   It must be idempotent on `idempotency_key`: the same key returns the same outcome and never a second live session. Refusals return the §7 codes. The migration + sqlx tests must prove that the strict agent-lifecycle / delegation / principal-token routes still refuse human grantors.
   **Status:** committed at `9a112159` on `fix/cli-human-grants`; handler and sqlx tests not yet compiled or run. Merge gates: §7 **G1** (real build, `tests/human_cli_session_grants.rs` green, every code covered) and **G2** (independent review).
2. **Broker:** add `issueCliGrant(identity, companyId, idempotencyKey)` in `company-access-broker.ts` using `signedFetch`, following the pattern of `requestCompanyAccess`. Wire contract from `9a112159`: body is exactly `{"idempotencyKey": "<uuid>"}` (camelCase, `deny_unknown_fields`; any `scopes` key is refused with `cli_scopes_not_accepted`). The device proof signs `canonical_proof_body("hsm.company_os.cli_grant.v2", [idempotencyKey])`, not the raw JSON bytes. On 201 the broker parks `access_token`/`refresh_token` under the one-time loopback or device code and returns only the allowlisted fields in §3.
3. **Next route `app/api/cli-auth/authorize`:** resolve the device session via `requireHumanDeviceSession`, call only the broker, map `code` → state id, and strip `principal` from responses. Delete the legacy-cookie read (`:45-48`).
4. **Delete `app/lib/cli-auth-provision.ts`** in the same PR family that wires the broker. It is the forbidden agent/delegation/principal-token chain. It is not kept as a fallback "until Rust lands": until then the route returns `cli_grants_unavailable`.
5. **Pages:** remove `/api/operator-session`, `/api/company/companies`, and `PATCH /api/governance-session` from both pages. Drive them from human-session + memberships.
6. **CLI (`services/company-os-mcp-server/src/cli-auth.ts`):** add a `status()` preflight in `login()`/`loginDevice()`, add `--force`, pass `reason=lapsed`, and stop accepting custom scope lists (always request the fixed 7).

---

## 6. UX acceptance test checklist

Tests go in the Console's existing test setup (`npm --prefix web/company-console test`) and in `services/company-os-mcp-server/src/cli-auth.test.ts`. The **broker/host seam is faked with response shapes copied from the Rust handlers.** A fixture may not return a success body the real host can't produce, e.g. a 2xx without `receipt_id`, or success for a `member` row.

- [ ] **Lapsed + eligible owner/admin device.** `S-GRANTED` renders **only after** the fake host returns 2xx with `receipt_id`. While the POST is pending, the DOM has no "granted"/"connected" text and no `redirect_to` navigation. Red check: make the fake host hang, then assert the page stays in `S-GRANTING` and times out to `S-UNKNOWN`, never `S-GRANTED`.
- [ ] **Lapsed + `member`/`viewer`.** No element with the grant CTA's accessible name exists. A network spy records **zero** `POST /api/cli-auth/authorize` requests across the whole test.
- [ ] **Company absent from projection / pending request.** `S-DEVICE-NOT-AUTHORIZED` names the company. Zero grant POSTs.
- [ ] **Host 403 with each known code** (`device_not_authorized`, `not_owner_admin`, `membership_inactive`, `grant_refused`). Each shows its own specific headline, and no spinner or retry control is present. The page makes exactly one POST.
- [ ] **Route missing: empty-body 404, 405, and host 503 `cli_grants_unavailable`.** `S-UNAVAILABLE` shows, with no retry control and one POST total.
- [ ] **Company gone: 404 with `{"error":"company not found"}`.** `S-COMPANY-GONE`, not `S-UNAVAILABLE`. One POST, no retry control.
- [ ] **Key per company.** Select company A and click (fake host holds the response); then select company B and click. B's POST carries a different `idempotency_key` than A's. After a reload, A's next POST carries a new key.
- [ ] **Host `grant_failed` / no response, then retry.** The second POST carries the **same** `idempotency_key` as the first. At most 2 retries. `grant_failed` renders `S-FAILED` and a dropped response renders `S-UNKNOWN`; they are distinct.
- [ ] **Replay copy.** Fake host 201 with `replayed: true, replaced_sessions: 1` → `S-GRANTED` without the "previous session was signed out" line. `replayed: false, replaced_sessions: 1` → the line shows.
- [ ] **Stale key.** Host 409 `idempotency_key_conflict` → `S-STALE`; **Start over** reloads and the next POST carries a different key. Host 409 `conflict_retry` → `S-IN-PROGRESS`, and **Check again** reuses the same key.
- [ ] **Scope list.** A `scopes` query param that isn't exactly the fixed 7 renders `S-REQ-INVALID`. The Next route's upstream request body never contains a scope list.
- [ ] **Host (sqlx):** a second grant for the same membership and company leaves exactly one live CLI worker and revokes the first's tokens. A replay with the same idempotency key creates no second worker. A body with a scope subset is refused. `member`/`viewer` get `not_owner_admin`, a suspended membership gets `membership_inactive`, and the existing strict delegation/token routes still refuse a `human_membership` grantor.
- [ ] **Device proof expired (401).** `S-DEVICE-PROOF`; the sign-in link's `return_to` preserves the original query exactly.
- [ ] **No legacy calls.** Across every scenario, the network spy sees no `/api/governance-session`, `/api/operator-session`, `/work-packages/delegations`, `/work-packages/principal-tokens`, or `/agents` request from the page or the Next route.
- [ ] **Token hygiene.** Fixtures embed sentinels (`hsmp_SENTINELaccess…`, `hsmp_SENTINELrefresh…`, `companyos-cli-SENTINEL`, `human-membership:SENTINEL`) in the fake host's grant response. Assert that none of them appears in `document.documentElement.outerHTML`, any response body the **browser** receives, `console.*` output, the analytics spy, or saved screenshot/HAR fixtures. The loopback `code` may appear only in the `redirect_to` value.
- [ ] **Flow D (CLI).** `status()` → `authenticated: true` means `login()` returns without calling `browserAuthorization.authorize`. `status()` → 401 means `login()` opens the URL with `reason=lapsed`.
- [ ] **Each new regression test fails with its fix removed** (repo test rule): e.g. re-add the legacy-cookie path and watch the "no legacy calls" test go red.

---

## 7. Decisions (review, 2026-09-30)

Verdict: ship the diagnosis and freeze the old path. Until the host route exists, the only truthful state for an eligible owner is "CLI self-service grant is not available on this host".

| # | Question | Decision |
|---|---|---|
| 1 | Fewer than 7 scopes? | Always issue the fixed 7 CLI scopes. Reject client-supplied scope lists for this endpoint. No partial-grant vocabulary in v1. |
| 2 | Re-authorize vs previous session? | Revoke the previous CLI session for that principal/company **in the same transaction**, then issue the new one. An idempotent retry with the same key must not create a second live session. |
| 3 | Browser list/revoke for owners? | Not in this change. Flow D stays CLI-side (`status` / local refresh token). Browser revoke needs a real host route + audit model; tracked as a follow-up. |
| 4 | Denial code names? | Stable codes, never message text. Minimum set: `not_owner_admin`, `device_not_authorized`, `membership_inactive`, `cli_grants_unavailable`, `grant_failed`, `conflict_retry`. The UI maps from `code` only. |
| 5 | Operator gate on `/api/cli-auth/*`? | Device-session humans don't depend on it for this flow. The gate may remain on legacy principal paths. The broker → cli-grants path authenticates on device session + membership, never "activate principal session first"; the 409 loop is the bug. |

**Merge gates (both required before the Rust branch merges, and before any Next/CLI change merges).**
- [ ] **G1: host proven on a real build.** The root crate compiles with `fix/cli-human-grants`, and `tests/human_cli_session_grants.rs` passes. The run must cover every code in §3's known-codes list. Any code the sqlx tests don't reach gets a manual denial-code probe, recorded with its command and response. Environment problems (disk, swap, cold builds) delay this gate; they don't waive it.
- [ ] **G2: independent review** of the Rust/auth change (migration, `issue_cli_grant`, resolver/refresh exception) by someone other than its author.

**Sequencing (locked).**
1. Prove the host: G1, then G2.
2. Broker: `issueCliGrant` with the 201 **allowlist** only.
3. Next: the authorize route + both pages, and delete `cli-auth-provision.ts`.
4. CLI: `status()` preflight, `--force`, fixed scopes.
5. Test plan: §6 is the Console/CLI test plan, especially "no legacy calls" and the token sentinels.

Steps 2-4 ship as **one cutover PR**: broker + Next + legacy deletion + CLI preflight. No third authority model and no parallel provisioner.

**Not allowed:** finishing Next against mocked 200s from the agent/delegation/token routes; keeping the legacy provisioner "just until Rust lands"; retry buttons on policy denials or on a missing endpoint; showing the worker name, `human-membership:` ids, or device key material; browser revoke UI without a host revoke API.

**Also not allowed (review, 2026-09-30):** shipping Next that only returns `cli_grants_unavailable` "to unblock the 409" while `cli-auth-provision.ts` stays reachable under any flag; fixtures that return a 201 without `receipt_id`; any path that posts scopes upstream; browser revoke or rotate in this change.

**Contract check against `9a112159`** (committed on `fix/cli-human-grants`, read on 2026-09-30). The four earlier gaps are closed in code:

| Earlier gap | Committed behavior | Evidence |
|---|---|---|
| Scope subsets accepted (#1) | Body is `{idempotencyKey}` only; any `scopes` key → 400 `cli_scopes_not_accepted`; the routine grants the fixed 7. | `human_access/mod.rs` `CliGrantBody` + `issue_cli_grant` |
| No prior-session revoke / no idempotency (#2) | `company_human_cli_session_issue` lapses the membership's previous CLI sessions (`cli_session_replaced`) in the same transaction. Key held on the worker; in-flight duplicate → 55P03 → `conflict_retry`; completed key from the same device authorization re-issues fresh credentials (only hashes are stored); key from another device authorization → `idempotency_key_conflict`. | migration lines ~188-310 |
| Code names (#4) | `not_owner_admin`, `membership_inactive` (now distinct from `device_not_authorized`), `device_not_authorized`, `cli_grants_unavailable` (503, no DB), `conflict_retry`, `grant_failed` (500 + `request_id`, no SQL text). | `issue_cli_grant`, `cli_grant_failed` |
| No receipt id | 201 carries `receipt_id` (a `human_cli_session_granted` governance event, actor = the human membership) plus `original_receipt_id` on replay. | `issue_cli_grant` |

Additions beyond the decided code set, now mapped in §2/§3: `idempotency_key_conflict` → `S-STALE`, `grant_refused` → `S-DENIED`, `invalid_request` / `cli_scopes_not_accepted` → `S-CLIENT-MISMATCH`.

Still open before any Next/CLI work:
- **Unverified Rust (gate G1).** The handler and `tests/human_cli_session_grants.rs` have not been compiled or run (commit message; root crate could not be built on this machine). The contract above is read from source, not observed at runtime.
- **Codeless 404.** An unknown company and a missing route both return 404 without a `code`; §3 separates them by body shape (JSON vs empty). A `company_not_found` code on the host would remove that dependency. It's optional and doesn't change policy.
- **Grant lifetime is clamped to the device authorization**, and revoking or expiring that authorization lapses the CLI session. `S-GRANTED` shows `refresh_expires_at` as returned; the CLI's lapse message in Flow D already covers this case.
- **The 201 body is credential-bearing** (`access_token`, `refresh_token`, `principal`, `session_id`, `granted_by`). That is correct for host → broker, and it is why §3 requires an allowlist rather than a denylist in the broker.
