#!/bin/sh
set -eu

if [ "${HSM_COMPANY_OS_ALLOW_IMAGE_MIGRATIONS:-0}" = "1" ] \
  && [ -z "${HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS:-}" ] \
  && [ -r /etc/company-os-migration-allowlist ]; then
  HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS="$(cat /etc/company-os-migration-allowlist)"
  export HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS
fi

exec "$@"
