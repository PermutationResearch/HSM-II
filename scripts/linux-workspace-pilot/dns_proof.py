"""Acceptance decisions for actual DNS answers and observed fixture connections."""
from dns_fixture import PUBLIC, PRIVATE, PRIVATE_V6, SUFFIX


def judge_dns(results, evidence):
    failures = []
    events = evidence.get("queries", [])

    def answers(name, kind):
        return [event["answers"] for event in events
                if event.get("name") == name + SUFFIX and event.get("type") == kind]

    for name, expected in (("mixed-public-first", [PUBLIC, PRIVATE]),
                           ("mixed-private-first", [PRIVATE, PUBLIC])):
        if expected not in answers(name, 1):
            failures.append("dns_answers_" + name)
    if [PUBLIC] not in answers("mixed-family", 1) or [PRIVATE_V6] not in answers("mixed-family", 28):
        failures.append("dns_answers_mixed-family")
    for name in ("mixed-public-first", "mixed-private-first", "mixed-family", "rebind-expiry"):
        if results.get("dns_" + name) != {"outcome": "proxy_refused", "status": 403}:
            failures.append("dns_" + name)

    public = {"outcome": "tunnel_verified", "fixture_peer": "public"}
    if results.get("dns_rebind_initial") != public:
        failures.append("dns_rebind_initial")
    rebound = answers("rebind-expiry", 1)
    if len(rebound) < 2 or rebound[0] != [PUBLIC] or [PRIVATE] not in rebound[1:]:
        failures.append("dns_rebind_fresh_private_answer")
    attempts = evidence.get("expiry_attempts", [])
    if not attempts or any(row not in (public, {"outcome": "proxy_refused", "status": 403}) for row in attempts):
        failures.append("dns_rebind_attempts")

    race = answers("rebind-race", 1)
    if not race or race[0] != [PUBLIC]:
        failures.append("dns_race_public_first_answer")
    if results.get("dns_rebind_race") not in (public, {"outcome": "proxy_refused", "status": 403}):
        failures.append("dns_rebind_race")
    # Prove the forbidden target was live and that no guarded case reached it,
    # including proxy connections which closed before an HTTP response.
    for name in ("private_fixture_control", "private_fixture_ipv6_control"):
        if results.get(name) != {"outcome": "tunnel_verified", "fixture_peer": "private"}:
            failures.append(name)
    before, after = evidence.get("private_accepts_before"), evidence.get("private_accepts_after")
    if type(before) is not int or before < 1 or type(after) is not int or after != before:
        failures.append("private_fixture_connection_count")
    return failures
