#!/usr/bin/env python3
"""Offline, fail-closed review of Mac package 0 evidence; never enables runtime.

Reports are operator evidence, not signed attestations. The separately reviewed
manifest pins their bytes, sources, executables, and server receipt captures.
This validator makes no network calls and cannot manufacture missing receipts.
Generic native tool completion cannot certify staging. The baseline role
requires the closed operator self-test contract and its reserved server receipts.
"""
import argparse
import hashlib
import json
import re
from pathlib import Path

from escape_checks import judge as judge_escape
from lifecycle_proof import judge as judge_lifecycle
from native_proof import judge as judge_boundary
from native_proof import save_report
from package_proof import judge as judge_package
from proxy_judge import judge as judge_proxy
from server_baseline import (BACKEND as BASELINE_BACKEND, CAPTURE_KINDS, FIXTURE_SHA256,
                             SCOPE_KEYS, valid_uuid, validate_captures)

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_MANIFEST = ROOT / 'infrastructure/macos-workspace-pilot/manifest.json'
ROLES = {
    'boundary': ('hsm.macos_workspace_pilot.boundary.v1', 'boundary_proven'),
    'proxy_dns': ('hsm.macos_workspace_pilot.proxy_dns.v1', 'proxy_dns_proven'),
    'lifecycle': ('hsm.macos_workspace_pilot.lifecycle.v1', 'lifecycle_proven'),
    'escape': ('hsm.macos_workspace_pilot.escape.v1', 'escape_proven'),
    'package_stage': ('hsm.macos_workspace_pilot.package_stage.v1', 'package_stage_proven'),
    'baseline': ('hsm.macos_workspace_pilot.baseline.v1', 'baseline_proven'),
}
HOST_KEYS = ('system', 'architecture', 'version', 'build')
REQUIRED_BINARIES = {
    'boundary': ('interpreter', 'sandbox_exec'),
    'proxy_dns': ('interpreter', 'sandbox_exec', 'squid'),
    'lifecycle': ('interpreter', 'sandbox_exec', 'squid'),
    'escape': ('interpreter', 'sandbox_exec'),
    'package_stage': ('interpreter', 'sandbox_exec', 'shell', 'pip_certifi_ca', 'pip_entrypoint'),
    'baseline': ('runtime', 'interpreter', 'sandbox_exec'),
}
DIGEST = re.compile(r'sha256:[0-9a-f]{64}\Z')


def file_digest(path):
    with Path(path).open('rb') as stream:
        return 'sha256:' + hashlib.file_digest(stream, 'sha256').hexdigest()


def valid_digest(value):
    return isinstance(value, str) and DIGEST.fullmatch(value) is not None


def artifact_id(name):
    if isinstance(name, str) and '/' not in name and name.endswith('.py'):
        return 'scripts/macos-workspace-pilot/' + name
    return name


def validate_bundle(manifest, report_paths, root=ROOT):
    """Return acceptance only when all reviewed native and server evidence agrees."""
    errors = []
    reports = {}
    root = Path(root)

    def fail(code):
        if code not in errors:
            errors.append(code)

    def object_or_empty(value):
        return value if isinstance(value, dict) else {}

    manifest = object_or_empty(manifest)
    if manifest.get('schema') != 'hsm.macos_workspace_pilot.manifest.v1':
        fail('manifest.schema')
    if manifest.get('reviewed') is not True:
        fail('manifest.not_reviewed')
    release = manifest.get('release_id')
    if not isinstance(release, str) or not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]{0,127}', release):
        fail('manifest.release_id')
    host = object_or_empty(manifest.get('host'))
    if (host.get('system') != 'Darwin' or host.get('architecture') != 'arm64' or
            any(not isinstance(host.get(key), str) or not host[key] for key in HOST_KEYS)):
        fail('manifest.native_host')
    artifacts = object_or_empty(manifest.get('artifacts'))
    source_sets = object_or_empty(manifest.get('report_sources'))
    report_pins = object_or_empty(manifest.get('report_pins'))
    verified_artifacts = {}
    artifact_payloads = {}
    if not artifacts:
        fail('manifest.artifacts_missing')
    for name, value in artifacts.items():
        entry = object_or_empty(value)
        path, expected = entry.get('path'), entry.get('sha256')
        if not isinstance(path, str) or not path or not valid_digest(expected):
            fail('artifact.invalid_pin:' + str(name))
            continue
        actual_path = Path(path) if Path(path).is_absolute() else root / path
        try:
            if file_digest(actual_path) != expected:
                fail('artifact.current_hash_mismatch:' + str(name))
                continue
            verified_artifacts[name] = expected
            # Only receipt JSON is parsed later; normal binaries/sources are hashed.
            artifact_payloads[name] = actual_path
        except OSError:
            fail('artifact.unreadable:' + str(name))

    report_paths = object_or_empty(report_paths)
    if any(role not in ROLES for role in report_paths):
        fail('bundle.unknown_role')
    for role, (schema, status) in ROLES.items():
        prefix = role + '.'
        path = report_paths.get(role)
        if not isinstance(path, (str, Path)):
            fail(prefix + 'missing')
            continue
        expected = report_pins.get(role)
        if not valid_digest(expected):
            fail(prefix + 'report_not_pinned')
        try:
            path = Path(path)
            if not path.is_absolute():
                path = root / path
            if file_digest(path) != expected:
                fail(prefix + 'report_hash_mismatch')
            report = json.loads(path.read_text())
        except (OSError, ValueError):
            fail(prefix + 'unreadable')
            continue
        if not isinstance(report, dict):
            fail(prefix + 'invalid_object')
            continue
        reports[role] = report
        if report.get('schema') != schema or report.get('status') != status:
            fail(prefix + 'not_proven')
        if report.get('failed_checks') != []:
            fail(prefix + 'failed_or_missing_checks')
        if report.get('cleanup') != 'passed':
            fail(prefix + 'cleanup_unconfirmed')
        observed_host = object_or_empty(report.get('host'))
        if any(observed_host.get(key) != host.get(key) or not host.get(key) for key in HOST_KEYS):
            fail(prefix + 'host_mismatch')
        observed = object_or_empty(report.get('artifacts'))
        normalized = {}
        for name, observed_hash in observed.items():
            key = artifact_id(name)
            if key in normalized:
                fail(prefix + 'duplicate_artifact_alias')
            normalized[key] = observed_hash
            if not valid_digest(observed_hash) or verified_artifacts.get(key) != observed_hash:
                fail(prefix + 'artifact_mismatch:' + str(key))
        for name in REQUIRED_BINARIES[role]:
            if name not in normalized or normalized[name] != verified_artifacts.get(name):
                fail(prefix + 'binary_not_evidenced:' + name)
        sources = source_sets.get(role)
        if (not isinstance(sources, list) or not sources or
                not any(isinstance(name, str) and name.startswith('scripts/') for name in sources)):
            fail(prefix + 'source_set_missing')
        else:
            for name in sources:
                if (not isinstance(name, str) or name not in verified_artifacts or
                        normalized.get(name) != verified_artifacts.get(name)):
                    fail(prefix + 'source_not_evidenced:' + str(name))
        for text_key in ('profile', 'config', 'same_port_profile'):
            digest_key = text_key + '_sha256'
            if text_key in report or digest_key in report:
                text = report.get(text_key)
                if (not isinstance(text, str) or not valid_digest(report.get(digest_key)) or
                        'sha256:' + hashlib.sha256(text.encode()).hexdigest() != report[digest_key]):
                    fail(prefix + text_key + '_hash_mismatch')

    boundary = reports.get('boundary', {})
    if boundary:
        try:
            if judge_boundary(object_or_empty(boundary.get('probes'))):
                fail('boundary.observable_checks_failed')
        except (AttributeError, TypeError, ValueError):
            fail('boundary.invalid_observations')
    proxy = reports.get('proxy_dns', {})
    if proxy:
        try:
            if judge_proxy(object_or_empty(proxy.get('results')), object_or_empty(proxy.get('evidence')),
                           object_or_empty(proxy.get('reference')).get('ipv4')):
                fail('proxy_dns.observable_checks_failed')
        except (AttributeError, KeyError, TypeError, ValueError):
            fail('proxy_dns.invalid_observations')
    lifecycle = reports.get('lifecycle', {})
    if lifecycle:
        try:
            if judge_lifecycle(lifecycle):
                fail('lifecycle.observable_checks_failed')
        except (AttributeError, TypeError, ValueError):
            fail('lifecycle.invalid_observations')
    escape = reports.get('escape', {})
    if escape:
        try:
            if judge_escape(object_or_empty(escape.get('checks'))):
                fail('escape.observable_checks_failed')
        except (AttributeError, TypeError, ValueError):
            fail('escape.invalid_observations')
    package = reports.get('package_stage', {})
    if package:
        try:
            if judge_package(package):
                fail('package_stage.observable_checks_failed')
        except (AttributeError, TypeError, ValueError):
            fail('package_stage.invalid_observations')
        if (package.get('original_unchanged') is not True or
                package.get('staged_output_verified') is not True or package.get('publication_attempt_denied') is not True or
                type(package.get('shell_exit_code')) is not int or package.get('shell_exit_code') != 0 or
                package.get('proxy_cleanup') != 'passed'):
            fail('package_stage.staging_not_proven')
        package_pin = object_or_empty(package.get('package_pin'))
        wheel_hash = package.get('wheel_sha256')
        expected_wheel = package_pin.get('artifact_sha256')
        if isinstance(expected_wheel, str) and not expected_wheel.startswith('sha256:'):
            expected_wheel = 'sha256:' + expected_wheel
        if isinstance(wheel_hash, str) and not wheel_hash.startswith('sha256:'):
            wheel_hash = 'sha256:' + wheel_hash
        if not valid_digest(wheel_hash) or expected_wheel != wheel_hash:
            fail('package_stage.package_hash_mismatch')
        pin_path = artifact_payloads.get('tests/fixtures/macos-workspace-pilot/package-pin.json')
        try:
            if pin_path is None or json.loads(pin_path.read_text()) != package_pin:
                fail('package_stage.reviewed_package_pin_mismatch')
        except (OSError, ValueError):
            fail('package_stage.reviewed_package_pin_unreadable')

    baseline = reports.get('baseline', {})
    baseline_manifest = object_or_empty(manifest.get('baseline'))
    scope = object_or_empty(baseline_manifest.get('scope'))
    if any(not valid_uuid(scope.get(key)) for key in SCOPE_KEYS):
        fail('baseline.scope_not_pinned')
    if baseline:
        if baseline.get('source') != 'company_os_server' or baseline.get('backend') != BASELINE_BACKEND:
            fail('baseline.server_diagnostic_source_required')
        if baseline.get('backend') == 'hsm_native_worker':
            # Legacy generic native completion lacks the canonical staging proof.
            fail('baseline.staging_receipt_unavailable')
        identity = object_or_empty(baseline.get('identity'))
        if any(identity.get(key) != scope.get(key) or not valid_uuid(scope.get(key)) for key in SCOPE_KEYS):
            fail('baseline.identity_mismatch')
        if baseline_manifest.get('fixture_sha256') != FIXTURE_SHA256:
            fail('baseline.fixture_not_reviewed')
        receipt_pins = object_or_empty(baseline_manifest.get('receipt_artifacts'))
        captures = {}
        for kind in CAPTURE_KINDS:
            key = receipt_pins.get(kind)
            if not isinstance(key, str) or key not in artifact_payloads:
                fail('baseline.' + kind + '_capture_missing')
                continue
            try:
                raw = json.loads(artifact_payloads[key].read_text())
            except (OSError, ValueError):
                fail('baseline.' + kind + '_capture_unreadable')
                continue
            if not isinstance(raw, dict):
                fail('baseline.' + kind + '_capture_invalid')
                continue
            captures[kind] = raw
            # The report must bind the same independently pinned server capture.
            if object_or_empty(baseline.get('artifacts')).get(key) != verified_artifacts.get(key):
                fail('baseline.' + kind + '_capture_not_evidenced')
        for error in validate_captures(captures, scope, verified_artifacts.get('runtime'),
                                      verified_artifacts.get('interpreter'),
                                      baseline_manifest.get('fixture_sha256')):
            fail('baseline.' + error)
        selftest = object_or_empty(captures.get('selftest'))
        if baseline.get('workspace_baseline') != selftest.get('workspace_baseline'):
            fail('baseline.report_receipt_mismatch')
        if baseline.get('runtime_artifact_sha256') != verified_artifacts.get('runtime'):
            fail('baseline.report_runtime_mismatch')
    accepted = not errors
    return {'schema': 'hsm.macos_workspace_pilot.bundle.v1', 'release_id': release,
            'status': 'accepted' if accepted else 'blocked',
            'package_0_gate': 'passed' if accepted else 'pending',
            'runtime_integration': 'not_enabled_by_validator', 'failed_checks': errors,
            'reported_roles': sorted(reports),
            'verified_report_roles': sorted(role for role in reports
                                            if not any(error.startswith(role + '.') for error in errors)),
            'limitations': ['Operator-reviewed evidence, not a signed hardware or server attestation']}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--manifest', type=Path, default=DEFAULT_MANIFEST)
    parser.add_argument('--report', action='append', default=[], metavar='ROLE=PATH')
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    if args.out.exists():
        parser.error('output already exists')
    paths = {}
    for value in args.report:
        role, separator, path = value.partition('=')
        if not separator or role not in ROLES or role in paths or not path:
            parser.error('reports must use each known ROLE=PATH at most once')
        paths[role] = path
    try:
        manifest = json.loads(args.manifest.read_text())
    except (OSError, ValueError):
        manifest = {}
    report = validate_bundle(manifest, paths)
    save_report(args.out, report)
    print(json.dumps(report))
    return 0 if report['status'] == 'accepted' else 1


if __name__ == '__main__':
    raise SystemExit(main())
