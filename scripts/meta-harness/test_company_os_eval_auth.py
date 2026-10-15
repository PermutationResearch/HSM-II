"""company_os_eval_auth.py: eval principal credentials reach only their own origin."""
import json
import subprocess

import httpx
import pytest

import company_os_eval_auth as eval_auth

HSM, NEXT = "http://127.0.0.1:3847", "http://127.0.0.1:3050"
COMPANY = "083b7e62-ff0b-47aa-9c89-bf9e09ffd883"


def make_auth(operator="op-secret"):
    return eval_auth.CompanyOsEvalAuth(
        access_token="access-1", company_id=COMPANY, transport_bearer="transport-1",
        operator_secret=operator, hsm_base=HSM, next_base=NEXT,
    )


def send(auth, url, headers=None):
    seen = []
    transport = httpx.MockTransport(lambda req: seen.append(req) or httpx.Response(200, json={}))
    with httpx.Client(auth=auth, transport=transport) as client:
        client.get(url, headers=headers)
    return seen[0].headers


def test_company_os_api_gets_transport_bearer_and_principal_headers():
    headers = send(make_auth(), f"{HSM}/api/company/companies/{COMPANY}/tasks")
    assert headers["authorization"] == "Bearer transport-1"
    assert headers["x-hsm-principal-token"] == "access-1"
    assert headers["x-hsm-principal-company-id"] == COMPANY
    assert "cookie" not in headers


def test_console_gets_operator_bearer_and_principal_cookies_but_no_transport_bearer():
    headers = send(make_auth(), f"{NEXT}/api/agent-chat-reply/stream")
    assert headers["authorization"] == "Bearer op-secret"
    assert headers["cookie"] == f"hsm_principal_company_id={COMPANY}; hsm_principal_token=access-1"
    assert "x-hsm-principal-token" not in headers


def test_console_keeps_an_explicit_operator_header():
    headers = send(make_auth(), f"{NEXT}/api/agent-chat-reply/stream", headers={"Authorization": "Bearer env-op"})
    assert headers["authorization"] == "Bearer env-op"


@pytest.mark.parametrize("url", ["https://openrouter.ai/api/v1/chat", "http://127.0.0.1:3848/run-ax", "http://localhost:3847/x"])
def test_other_origins_get_no_credentials(url):
    headers = send(make_auth(), url)
    assert not {"authorization", "cookie", "x-hsm-principal-token", "x-hsm-principal-company-id"} & set(headers), url


@pytest.fixture
def home(tmp_path, monkeypatch):
    monkeypatch.setenv("HSMII_HOME", str(tmp_path))
    monkeypatch.delenv("HSM_EVAL_PRINCIPAL_HOME", raising=False)
    monkeypatch.delenv("HSM_COMPANY_API_BEARER_FILE", raising=False)
    monkeypatch.delenv("OPERATOR_SECRET", raising=False)
    monkeypatch.delenv("HSM_OPERATOR_SECRET", raising=False)
    return tmp_path


def sign_in(home, monkeypatch, company=COMPANY, returncode=0):
    store = home / "eval-runner"
    store.mkdir(mode=0o700)
    (store / "cli-refresh.json").write_text("{}")
    for name, value in (("company-os-api.bearer", "transport-1"), ("company-os-operator.secret", "op-file")):
        (home / name).write_text(value + "\n")
        (home / name).chmod(0o600)
    out = json.dumps({"access_token": "access-1", "company_id": company, "principal": "p", "scopes": []})
    monkeypatch.setattr(eval_auth.subprocess, "run", lambda *a, **k: subprocess.CompletedProcess(
        a, returncode, stdout=out, stderr="refresh token revoked"))


def test_no_eval_session_means_no_auth(home):
    assert eval_auth.load(COMPANY, HSM, NEXT) is None


def test_load_reads_private_host_files(home, monkeypatch):
    sign_in(home, monkeypatch)
    headers = send(eval_auth.load(COMPANY.upper(), HSM, NEXT), f"{NEXT}/api/agent-chat-reply/stream")
    assert headers["authorization"] == "Bearer op-file"


def test_load_refuses_a_session_bound_to_another_company(home, monkeypatch):
    sign_in(home, monkeypatch, company="00000000-0000-0000-0000-000000000001")
    with pytest.raises(RuntimeError, match="bound to company"):
        eval_auth.load(COMPANY, HSM, NEXT)


def test_load_fails_closed_when_refresh_fails(home, monkeypatch):
    sign_in(home, monkeypatch, returncode=2)
    with pytest.raises(RuntimeError, match="refresh token revoked"):
        eval_auth.load(COMPANY, HSM, NEXT)


def test_load_refuses_a_world_readable_bearer(home, monkeypatch):
    sign_in(home, monkeypatch)
    (home / "company-os-api.bearer").chmod(0o644)
    with pytest.raises(PermissionError, match="mode 0600"):
        eval_auth.load(COMPANY, HSM, NEXT)
