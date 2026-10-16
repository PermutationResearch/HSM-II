"""
company_os_eval_auth.py — authenticate live eval requests with the eval runner's own principal.

The eval principal is a dedicated Company OS CLI device session (see
eval_principal.mjs): narrow scopes, 1-hour access tokens, rotating refresh.
Each eval process asks the helper for a current access token once, then
attaches credentials per origin:

    Company OS API (HSM_URL, :3847)   Authorization: Bearer <host transport bearer>
                                      x-hsm-principal-token / x-hsm-principal-company-id
    Console (NEXT_URL, :3050)         Authorization: Bearer <operator secret>, when one exists
                                      cookies hsm_principal_company_id / hsm_principal_token

Nothing else receives them. With no eval session on disk, `load()` returns
None and requests go out as before.

Fixture companies (golden_vertical.py) skip the device session: the eval runner
created the disposable company, so it holds that company's bootstrap owner
token in ${HSMII_HOME:-~/.hsmii}/eval-fixtures/<company id>.json (mode 0600).
`load()` uses that file only when it names the same company and says
`lifecycle: fixture`; owner authority never reaches an operating company.
A turn for a roster persona uses that agent's own short-lived token from the
same file, because Company OS requires the acting agent to match the
authenticated principal.
"""

from __future__ import annotations

import json
import os
import stat
import subprocess
from pathlib import Path
from urllib.parse import urlsplit

import httpx

HERE = Path(__file__).resolve().parent


def _auth_home() -> Path:
    return Path(os.environ.get("HSMII_HOME") or Path.home() / ".hsmii")


def store_path() -> Path:
    home = os.environ.get("HSM_EVAL_PRINCIPAL_HOME") or _auth_home() / "eval-runner"
    return Path(home) / "cli-refresh.json"


def _read_private(path: Path) -> str:
    st = path.lstat()
    if not stat.S_ISREG(st.st_mode) or st.st_mode & 0o077:
        raise PermissionError(f"{path} must be a regular file with mode 0600")
    return path.read_text().strip()


def _origin(url: str) -> tuple[str, str, int]:
    parts = urlsplit(url)
    return parts.scheme, parts.hostname or "", parts.port or (443 if parts.scheme == "https" else 80)


class CompanyOsEvalAuth(httpx.Auth):
    def __init__(self, *, access_token: str, company_id: str, transport_bearer: str,
                 operator_secret: str, hsm_base: str, next_base: str):
        self.access_token = access_token
        self.company_id = company_id
        self._transport = transport_bearer
        self._operator = operator_secret
        self._hsm = _origin(hsm_base)
        self._next = _origin(next_base)

    def auth_flow(self, request: httpx.Request):
        origin = (request.url.scheme, request.url.host, request.url.port or (443 if request.url.scheme == "https" else 80))
        if origin == self._hsm:
            request.headers["Authorization"] = f"Bearer {self._transport}"
            request.headers["x-hsm-principal-token"] = self.access_token
            request.headers["x-hsm-principal-company-id"] = self.company_id
        elif origin == self._next:
            if self._operator and "Authorization" not in request.headers:
                request.headers["Authorization"] = f"Bearer {self._operator}"
            request.headers["Cookie"] = (
                f"hsm_principal_company_id={self.company_id}; hsm_principal_token={self.access_token}"
            )
        yield request


def fixture_path(company_id: str) -> Path:
    return _auth_home() / "eval-fixtures" / f"{company_id.lower()}.json"


def read_fixture(company_id: str) -> dict:
    """The fixture state golden_vertical.py wrote, refused unless it is a fixture for this company."""
    path = fixture_path(company_id)
    state = json.loads(_read_private(path))
    if state.get("lifecycle") != "fixture" or str(state.get("company_id", "")).lower() != company_id.lower():
        raise RuntimeError(f"{path} is not a fixture credential for company {company_id}")
    return state


def load(company_id: str, hsm_base: str, next_base: str, persona: str | None = None) -> CompanyOsEvalAuth | None:
    """Return auth for this company's eval principal, or None when no eval session exists.

    For a fixture, `persona` selects that roster agent's own token; without one
    the owner token is used. Raises when a session exists but cannot be used,
    so an eval never silently falls back to unauthenticated requests or to a
    principal other than the one it acts as.
    """
    if fixture_path(company_id).exists():
        state = read_fixture(company_id)
        token = state["principal_token"]
        if persona:
            identity = (state.get("agents") or {}).get(persona)
            if not identity:
                raise RuntimeError(f"fixture {company_id} has no identity for persona {persona!r}")
            token = identity["token"]
        return _with_host_credentials(token, state["company_id"], hsm_base, next_base)
    if not store_path().exists():
        return None
    proc = subprocess.run(
        ["node", str(HERE / "eval_principal.mjs"), "access"],
        capture_output=True, text=True, timeout=60,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"eval principal refresh failed: {proc.stderr.strip()}")
    access = json.loads(proc.stdout)
    if access["company_id"].lower() != company_id.lower():
        raise RuntimeError(
            f"eval principal is bound to company {access['company_id']}, not {company_id}; "
            "run eval_principal.mjs login --force --company <id>"
        )
    return _with_host_credentials(access["access_token"], access["company_id"], hsm_base, next_base)


def host_bearer() -> str:
    home = _auth_home()
    return _read_private(Path(os.environ.get("HSM_COMPANY_API_BEARER_FILE") or home / "company-os-api.bearer"))


def _with_host_credentials(access_token: str, company_id: str, hsm_base: str, next_base: str) -> CompanyOsEvalAuth:
    home = _auth_home()
    operator = (os.environ.get("OPERATOR_SECRET") or os.environ.get("HSM_OPERATOR_SECRET") or "").strip()
    operator_file = home / "company-os-operator.secret"
    if not operator and operator_file.exists():
        operator = _read_private(operator_file)
    return CompanyOsEvalAuth(
        access_token=access_token,
        company_id=company_id,
        transport_bearer=host_bearer(),
        operator_secret=operator,
        hsm_base=hsm_base,
        next_base=next_base,
    )
