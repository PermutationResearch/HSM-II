#!/usr/bin/env python3
"""
Company OS hosted API smoke test (health + optional company list).

Requires a reachable `hsm_console` (Company OS API) and credentials:

  export HSM_COMPANY_API_URL=https://your-host.example
  export HSM_COMPANY_API_TOKEN=your-bearer-token

`HSM_COMPANY_API_URL` must not include a trailing slash. The script calls
`GET {url}/api/company/health` and, on success, `GET {url}/api/company/companies`.
"""

from __future__ import annotations

import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request


def _is_local_host(hostname: str | None) -> bool:
    return hostname in {"localhost", "127.0.0.1", "::1"}


def validate_base_url(base: str) -> str:
    parsed = urllib.parse.urlparse(base)
    if parsed.username or parsed.password:
        raise ValueError("HSM_COMPANY_API_URL must not include embedded credentials")
    if parsed.scheme == "https":
        return base
    if parsed.scheme == "http" and _is_local_host(parsed.hostname):
        return base
    raise ValueError(
        "HSM_COMPANY_API_URL must be https://..., or http://localhost for local development"
    )


def main() -> int:
    base = (os.environ.get("HSM_COMPANY_API_URL") or "").strip().rstrip("/")
    token = (os.environ.get("HSM_COMPANY_API_TOKEN") or "").strip()
    if not base or not token:
        print(
            "Set HSM_COMPANY_API_URL and HSM_COMPANY_API_TOKEN (Bearer value).\n"
            "Example:\n"
            "  export HSM_COMPANY_API_URL=https://company-os.example.com\n"
            "  export HSM_COMPANY_API_TOKEN=…\n"
            "  python3 examples/python_quickstart.py",
            file=sys.stderr,
        )
        return 2
    try:
        base = validate_base_url(base)
    except ValueError as e:
        print(f"Invalid HSM_COMPANY_API_URL: {e}", file=sys.stderr)
        return 2

    health_url = f"{base}/api/company/health"
    req = urllib.request.Request(
        health_url,
        headers={"Accept": "application/json", "Authorization": f"Bearer {token}"},
        method="GET",
    )
    try:
        with urllib.request.urlopen(req, timeout=20) as resp:
            body = resp.read().decode("utf-8", errors="replace")
    except urllib.error.HTTPError as e:
        print(f"GET {health_url} -> HTTP {e.code}", file=sys.stderr)
        try:
            print(e.read().decode("utf-8", errors="replace"), file=sys.stderr)
        except Exception:
            pass
        return 1
    except urllib.error.URLError as e:
        print(f"GET {health_url} failed: {e}", file=sys.stderr)
        return 1

    try:
        health = json.loads(body)
    except json.JSONDecodeError:
        print(body)
        return 1

    print("health:", json.dumps(health, indent=2))
    if not health.get("postgres_ok"):
        print("warning: postgres_ok is false — check HSM_COMPANY_OS_DATABASE_URL on server", file=sys.stderr)

    companies_url = f"{base}/api/company/companies"
    req2 = urllib.request.Request(
        companies_url,
        headers={"Accept": "application/json", "Authorization": f"Bearer {token}"},
        method="GET",
    )
    try:
        with urllib.request.urlopen(req2, timeout=20) as resp:
            companies_body = resp.read().decode("utf-8", errors="replace")
    except urllib.error.HTTPError as e:
        print(f"GET {companies_url} -> HTTP {e.code}", file=sys.stderr)
        return 1
    except urllib.error.URLError as e:
        print(f"GET {companies_url} failed: {e}", file=sys.stderr)
        return 1

    try:
        companies = json.loads(companies_body)
    except json.JSONDecodeError:
        print(companies_body)
        return 1

    print("companies:", json.dumps(companies, indent=2)[:4000])
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
