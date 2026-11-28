#!/usr/bin/env python3
"""Reproduce the package proof with an owned, source-pinned proxy configuration."""
import argparse
import json
import tempfile
from pathlib import Path

from lifecycle import Session
from native_proof import digest, save_report
from package_proof import PIN, run

HERE = Path(__file__).resolve().parent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    if args.out.exists():
        parser.error('output already exists')
    report = {'status': 'blocked', 'package_0_gate': 'pending', 'failed_checks': [], 'cleanup': 'not_started'}
    try:
        with tempfile.TemporaryDirectory(prefix='hsm-mac-package-', dir='/private/tmp') as root:
            session = Session(Path(root) / 'proxy', hosts=('files.pythonhosted.org',))
            try:
                session.start(workload=False)
                report = run(session.stage, session.port, json.loads(PIN.read_text()), session.credential)
                report['config'] = session.config.read_text()
                report['config_sha256'] = digest(session.config)
                report['artifacts'].update({f'scripts/macos-workspace-pilot/{name}': digest(HERE / name)
                                            for name in ('package_lab.py', 'lifecycle.py', 'proxy_proof.py')})
                report['artifacts']['squid'] = digest('/opt/homebrew/opt/squid/sbin/squid')
            finally:
                session.close()
            report['proxy_cleanup'] = 'passed'
    except Exception as error:
        report['status'] = 'blocked'
        report['failed_checks'].append(type(error).__name__)
        report['proxy_cleanup'] = 'unconfirmed'
    save_report(args.out, report)
    print(json.dumps({'status': report['status'], 'failed_checks': report['failed_checks'], 'report': str(args.out)}))
    return 0 if report['status'] == 'package_stage_proven' else 1


if __name__ == '__main__':
    raise SystemExit(main())
