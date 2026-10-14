#!/usr/bin/env bash
# company-os-dev-access.sh — make this Mac's console device an owner of your local companies.
#
# Development only. On a developer Mac you should be able to open the
# console and try things. This takes the device identity the console signs
# with (login Keychain, else ~/.hsmii/company-os-device-identity.json),
# registers it in the LOCAL Company OS database if it is missing, and makes
# its person an active owner of every company (or only --company <uuid>).
# Safe to re-run. Refuses any database that is not on this machine.
#
#   bash scripts/company-os-dev-access.sh [--company <uuid>]
#
# Database: HSM_COMPANY_OS_DATABASE_URL, else
# postgresql://127.0.0.1:5432/hsm_company_os (the local runtime default).
set -euo pipefail

company=""
if [[ "${1:-}" == "--company" ]]; then company="${2:?--company needs a uuid}"; fi

service="com.hsmii.company-os.device-identity"
home="${HSM_COMPANY_OS_AUTH_HOME:-$HOME/.hsmii}"
db="${HSM_COMPANY_OS_DATABASE_URL:-postgresql://127.0.0.1:5432/hsm_company_os}"
console="${COMPANY_OS_CONSOLE_URL:-http://localhost:3050}"
psql_bin="$(command -v psql || true)"
[[ -n "$psql_bin" ]] || psql_bin="/opt/homebrew/opt/postgresql@16/bin/psql"

host="$(node -e 'const u = new URL(process.argv[1]); console.log(u.hostname || "localhost")' "$db")"
case "$host" in
  127.0.0.1 | localhost | ::1 | "[::1]") ;;
  *) echo "Refusing: $host is not this machine. Dev access only touches a local database." >&2; exit 1 ;;
esac

if raw="$(/usr/bin/security find-generic-password -s "$service" -a primary -w 2>/dev/null)"; then
  source_name="login Keychain"
elif [[ -f "$home/company-os-device-identity.json" ]]; then
  raw="$(cat "$home/company-os-device-identity.json")"
  source_name="$home/company-os-device-identity.json"
else
  echo "No console device identity yet. Open $console/operator-login once, then re-run." >&2
  exit 1
fi

# Only public fields leave this pipe; the private key never reaches argv or psql.
read -r device_id identity_id public_key < <(printf '%s' "$raw" | node -e '
  let s = ""; process.stdin.on("data", (d) => (s += d)).on("end", () => {
    const v = JSON.parse(s);
    const uuid = /^[0-9a-f-]{36}$/i;
    if (!uuid.test(v.deviceId) || !uuid.test(v.humanIdentityId) || !/^[A-Za-z0-9+/]{43}=$/.test(v.publicKeyBase64 || "")) {
      console.error("not a Company OS device identity"); process.exit(1);
    }
    console.log(v.deviceId, v.humanIdentityId, v.publicKeyBase64);
  });')
echo "Device $device_id from the $source_name"

"$psql_bin" -X -q -At -v ON_ERROR_STOP=1 -d "$db" \
  -v device_id="$device_id" -v identity_id="$identity_id" -v public_key="$public_key" -v company="$company" <<'SQL'
BEGIN;
INSERT INTO human_identities (id, display_name)
VALUES (:'identity_id', 'This Mac (dev)')
ON CONFLICT (id) DO UPDATE SET status = 'active', updated_at = clock_timestamp()
  WHERE human_identities.status <> 'active';

INSERT INTO human_devices (id, human_identity_id, display_name, public_key_base64, key_thumbprint)
VALUES (:'device_id', :'identity_id', 'This Mac (dev)', :'public_key',
        encode(sha256(decode(:'public_key', 'base64')), 'hex'))
ON CONFLICT (id) DO UPDATE SET status = 'active', revoked_at = NULL
  WHERE human_devices.status <> 'active';

-- Each grant is recorded as approved by an existing owner of that company.
WITH targets AS (
  SELECT c.id AS company_id,
         (SELECT m.id FROM company_human_memberships m
           WHERE m.company_id = c.id AND m.role = 'owner' AND m.status = 'active'
             AND m.human_identity_id <> :'identity_id'
           ORDER BY m.created_at LIMIT 1) AS approver
    FROM companies c
   WHERE :'company' = '' OR c.id = NULLIF(:'company', '')::uuid
)
INSERT INTO company_human_memberships
  (company_id, human_identity_id, role, status, approved_by_principal_kind, approved_by_principal_id)
SELECT company_id, :'identity_id', 'owner', 'active', 'human_membership', approver
  FROM targets WHERE approver IS NOT NULL
ON CONFLICT (company_id, human_identity_id) DO UPDATE
   SET role = 'owner', status = 'active', revoked_at = NULL, revocation_reason = NULL,
       authorization_version = company_human_memberships.authorization_version + 1,
       updated_at = clock_timestamp()
 WHERE NOT (company_human_memberships.role = 'owner' AND company_human_memberships.status = 'active');

-- A membership only counts on a device the company has authorized.
INSERT INTO company_device_authorizations
  (company_id, membership_id, device_id, approved_by_principal_kind, approved_by_principal_id, approval_source)
SELECT m.company_id, m.id, :'device_id', 'human_membership', m.approved_by_principal_id, 'owner_recovery'
  FROM company_human_memberships m
 WHERE m.human_identity_id = :'identity_id' AND m.role = 'owner' AND m.status = 'active'
   AND (:'company' = '' OR m.company_id = NULLIF(:'company', '')::uuid)
ON CONFLICT (membership_id, device_id) DO UPDATE
   SET status = 'active', revoked_at = NULL, revocation_reason = NULL, expires_at = NULL,
       authorization_version = company_device_authorizations.authorization_version + 1
 WHERE company_device_authorizations.status <> 'active'
    OR company_device_authorizations.expires_at IS NOT NULL;
COMMIT;

SELECT 'owner of ' || c.id || '  ' || COALESCE(NULLIF(c.display_name, ''), c.slug)
  FROM company_human_memberships m
  JOIN companies c ON c.id = m.company_id
  JOIN company_device_authorizations a
    ON a.membership_id = m.id AND a.device_id = :'device_id' AND a.status = 'active'
 WHERE m.human_identity_id = :'identity_id' AND m.role = 'owner' AND m.status = 'active'
 ORDER BY 1;
SQL
echo "Done. Open $console/operator-login and choose Continue on this device."
