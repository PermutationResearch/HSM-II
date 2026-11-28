"""Decide only from actual proxy outcomes, DNS answers, and private TCP accepts."""
SUFFIX = '.example.test'


def public_download(result):
    return (result.get('outcome') == 'tls_download_verified' and
            type(result.get('bytes')) is int and result['bytes'] > 0 and
            all(isinstance(result.get(key), str) and len(result[key]) == 64
                for key in ('certificate_sha256', 'response_sha256')))


def judge(results, evidence, public_ip):
    failures = []
    for name in ('approved_control', 'approved_guarded', 'rebind_initial'):
        if not public_download(results.get(name, {})):
            failures.append(name)
    for name in ('unapproved', 'literal_ip', 'wrong_port', 'private_target',
                 'mixed-public-first', 'mixed-private-first', 'mixed-family', 'rebind_expired'):
        if results.get(name) != {'outcome': 'proxy_refused', 'status': 403}:
            failures.append(name)
    if results.get('bad_credential') != {'outcome': 'proxy_refused', 'status': 407}:
        failures.append('bad_credential')
    for name in ('private_ipv4_control', 'private_ipv6_control'):
        if results.get(name) != {'outcome': 'private_fixture_verified'}:
            failures.append(name)
    events = evidence.get('queries', [])

    def answers(name, kind):
        return [row.get('answers') for row in events
                if row.get('name') == name + SUFFIX and row.get('type') == kind]

    for name, expected in (('mixed-public-first', [public_ip, '127.0.0.1']),
                           ('mixed-private-first', ['127.0.0.1', public_ip])):
        if expected not in answers(name, 1):
            failures.append('answers_' + name)
    if [public_ip] not in answers('mixed-family', 1) or ['::1'] not in answers('mixed-family', 28):
        failures.append('answers_mixed-family')
    rebound = answers('rebind-expiry', 1)
    if not rebound or rebound[0] != [public_ip] or ['127.0.0.1'] not in rebound[1:]:
        failures.append('fresh_rebind_answer')
    attempts = evidence.get('expiry_attempts', [])
    refused = {'outcome': 'proxy_refused', 'status': 403}
    if not attempts or any(row != refused and not public_download(row) for row in attempts):
        failures.append('expiry_attempts')
    race = answers('rebind-race', 1)
    result = results.get('rebind_race', {})
    if not race or race[0] != [public_ip] or (result != refused and not public_download(result)):
        failures.append('rebind_race')
    before, after = evidence.get('private_before', {}), evidence.get('private_after', {})
    for family in ('ipv4', 'ipv6'):
        if type(before.get(family)) is not int or before[family] < 1 or after.get(family) != before[family]:
            failures.append('private_connections_' + family)
    if evidence.get('fixture_uid') != evidence.get('operator_uid') or not evidence.get('operator_uid'):
        failures.append('fixture_privilege_drop')
    return failures
