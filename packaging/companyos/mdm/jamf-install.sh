#!/usr/bin/env bash
set -euo pipefail
# Upload a signed Company OS air-gap bundle with this script in Jamf. The token
# arrives from a short-lived parameter and is passed directly to the installer.
BUNDLE_PATH="${4:?Jamf parameter 4 must be the signed bundle path}"
ORG_SLUG="${5:?Jamf parameter 5 must be the organization slug}"
ENROLL_TOKEN="${6:?Jamf parameter 6 must be a short-lived enrollment token}"
exec "$(dirname "$0")/../install.sh" --bundle "$BUNDLE_PATH" --org "$ORG_SLUG" --token "$ENROLL_TOKEN"
