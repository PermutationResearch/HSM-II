# Company OS investor demo mode

Investor access is a hosted, isolated sandbox. It is not a downloadable copy
of Company OS and it is not a production company membership.

## Recommended delivery model

Give an investor one invite URL:

`https://console.example.com/investor-demo/accept?code=cos_demo_...`

The investor needs no repository, runtime, database, connector credential, or
AI-provider key. The browser gets an HttpOnly company_os_demo_session cookie
from the Next.js console. The Company OS transport bearer, demo administrator
secret, principal tokens, and pack files stay server-side.

This is safer than shipping a desktop bundle containing the runtime or a pack:
the hosted sandbox can be expired or revoked, and the investor only sees
synthetic workflow fixtures.

## Server configuration

Set these values on the Company OS API and the Company Console server:

```bash
HSM_COMPANY_API_BEARER_TOKEN=<long-random-transport-secret>
HSM_COMPANY_OS_DEMO_ADMIN_TOKEN=<different-long-random-demo-admin-secret>
```

The demo admin token is only used by the server-to-server provisioning and
revocation routes. It must not be a NEXT_PUBLIC_* variable, committed to the
repository, or sent to the investor browser.

The API migration is applied through the normal Company OS migration process.
It adds the demo trial/session/event tables and narrow security-definer token
exchange functions. Plaintext invite and session tokens are not persisted.

## Create an invite

The operator-authenticated Next route is:

```bash
curl -fsS -X POST \
  -H "Authorization: Bearer $OPERATOR_SECRET" \
  -H "Content-Type: application/json" \
  -d '{"label":"Investor preview","expiresHours":72,"maxActions":12}' \
  http://127.0.0.1:3050/api/investor-demo/admin/trials
```

The response contains invitePath and inviteCode exactly once. Copy the
path into the investor message. The response does not contain a company
principal, Company OS bearer, connector credential, pack content, or
production company id.

For a production deployment, put the invite path behind the deployment's
normal HTTPS/custom-domain boundary. Do not paste the invite into a public
issue, analytics event, or log.

## Revoke or inspect a trial

The operator-authenticated routes are:

```text
GET  /api/investor-demo/admin/trials/:trialId
POST /api/investor-demo/admin/trials/:trialId
```

The POST revokes the trial and all active demo sessions. Expiration also
invalidates the session automatically. Revocation does not delete the
synthetic tenant; cleanup can be handled by a future retention job without
touching any production tenant.

## Investor surface

The investor route tree is intentionally separate from /workspace:

- /investor-demo/accept accepts the one-time invite.
- /investor-demo/workspace opens on a Company OS desktop Home view that shows
  the operating loop in plain language, the active company/pack context, and
  concrete incoming requests. Selecting a request opens one of four bounded
  synthetic workflows with its prepared artifact, evidence, receipt, and
  human-review boundary.
- /api/investor-demo/redeem exchanges the invite server-side.
- /api/investor-demo/session returns only safe demo metadata.
- /api/investor-demo/action runs a fixed fixture and returns a preview plus
  a receipt.

The available workflows are document preparation, invoice preparation,
maintenance routing, and meeting-memory summarization. They cannot send email,
contact a vendor, create a payment commitment, access arbitrary workspace
files, export a pack, or select a production company.

## Security contract

```text
operator auth + server-held demo admin secret
        ↓
synthetic tenant + reference pack seed
        ↓
one-time invite hash
        ↓
short-lived session hash
        ↓
fixed workflow allow-list
        ↓
synthetic output + append-only demo receipt
```

The demo pack is descriptive and contains no connector bindings or private
content. The investor UI displays the adapted Velora Core document style as a
reference outcome; it does not expose the Gestion Velora pack files or
document source.
