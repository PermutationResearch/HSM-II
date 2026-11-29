#!/usr/bin/env python3
"""Parse and render current, passed observer API captures from one private lane."""
import argparse
import json
import os
import subprocess
from pathlib import Path

from host_transport_runtime import require
from integration_runtime import workflow_environment
from native_proof import digest, save_report

CAPTURES = ('empty-observer-status', 'real-observers-connected', 'real-observers-stopped',
            'observer-status-after-server-restart', 'missing-real-observer-journal',
            'stale-observer-status', 'capped-observer-status', 'inactive-observer-status',
            'other-company-observers', 'legacy-host-status-with-observers',
            'legacy-host-status-after-observer-cap')


def run(evidence_root, binary, source_root):
    lane, _ = workflow_environment(os.environ)
    root = Path(evidence_root).resolve()
    source_root, binary = Path(source_root).resolve(), Path(binary).resolve()
    reports = sorted(root.glob(lane + '-*/observers.json'), key=lambda path: path.stat().st_mtime_ns)
    require(bool(reports), 'current private observer report missing')
    path = reports[-1]
    report = json.loads(path.read_text())
    require(report.get('schema') == 'hsm.macos_workspace_observers.runtime.v1'
            and report.get('database_lane') == lane and report.get('passed') is True
            and report.get('cleanup') == 'passed'
            and report.get('runtimeIntegration') == 'blocked'
            and report.get('activationAvailable') is False, 'current observer report did not pass')
    require(report['runtime_artifact_sha256'] == digest(binary)
            and report['driver_sha256'] == digest(source_root / 'scripts/macos-workspace-pilot/observer_runtime.py'),
            'observer report is not from current runtime/driver')
    for name, expected in report['source_artifacts'].items():
        relative = Path(name)
        require(not relative.is_absolute() and '..' not in relative.parts, 'unsafe source artifact name')
        require(digest(source_root / relative) == expected, 'observer source changed after report')
    command = ['npm', '--prefix', str(source_root / 'web/company-console'), 'run',
               'test:macos-workspace-host-observers', '--']
    captures = {}
    for name in CAPTURES:
        capture = path.parent / (name + '.json')
        require(digest(capture) == report['artifacts'][name], 'observer API capture changed')
        captures[name] = {'path': str(capture), 'sha256': digest(capture)}
        command.extend(('--capture', str(capture)))
    outcome = subprocess.run(command, cwd=source_root, capture_output=True, text=True, timeout=90)
    log = path.parent / 'dashboard-replay.log'
    log.write_text(outcome.stdout + outcome.stderr)
    log.chmod(0o600)
    require(outcome.returncode == 0, 'actual observer API capture parser/render checks failed')
    for name, item in captures.items():
        capture = Path(item['path'])
        require(digest(capture) == item['sha256'], 'dashboard replay modified API capture')
        rendered = Path(str(capture) + '.rendered.html')
        require(rendered.is_file() and rendered.stat().st_size > 0, 'dashboard capture render missing')
        item['rendered_sha256'] = digest(rendered)
    result = {'schema': 'hsm.macos_workspace_observers.dashboard_replay.v1', 'passed': True,
              'database_lane': lane, 'runtimeIntegration': 'blocked', 'activationAvailable': False,
              'runtime_report_sha256': digest(path), 'captures': captures, 'log_sha256': digest(log)}
    save_report(path.parent / 'dashboard-replay.json', result)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--evidence-dir', required=True, type=Path)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--source-root', default=Path.cwd(), type=Path)
    args = parser.parse_args()
    try:
        result = run(args.evidence_dir, args.binary, args.source_root)
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        print(json.dumps({'passed': False, 'reason': type(error).__name__}))
        return 1
    print(json.dumps({'passed': result['passed'], 'database_lane': result['database_lane'],
                      'actual_api_captures': len(result['captures'])}))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
