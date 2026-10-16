#!/usr/bin/env python3
"""Export bounded activity summaries using solos-data's correction-aware reader."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

SQL = " UNION ALL ".join(
    f"SELECT '{kind}' AS kind, {label} AS label, CAST(count(*) AS VARCHAR) AS count, "
    "min(slot) AS first_slot, max(slot) AS last_slot, "
    "min(block_time) AS first_block_time, max(block_time) AS last_block_time "
    f"FROM {table} {where} GROUP BY {label}"
    for kind, table, label, where in [
        ('fills', 'fills', "coalesce(asset_symbol, '(unknown)')", 'WHERE committed = true'),
        ('funding_payments', 'funding_events', "coalesce(asset_symbol, '(unknown)')", 'WHERE committed = true'),
        ('decode_status', 'decoded_transactions', "coalesce(status, '(unknown)')", ''),
        ('decode_errors', 'decode_errors', "'quarantined_payloads'", ''),
    ]
) + " ORDER BY kind, label LIMIT 1001"


def export(command, output):
    # An argv list, never a shell command. Upstream owns leases and deduplication.
    result = subprocess.run(command + ['query', '--sql', SQL], check=True,
                            capture_output=True, text=True, timeout=120)
    data = json.loads(result.stdout)
    rows = data['rows']
    if not isinstance(rows, list) or len(rows) > 1000:
        raise ValueError('summary exceeds 1000 rows or has invalid rows')
    for row in rows:
        if row['kind'] not in {'fills', 'funding_payments', 'decode_status', 'decode_errors'}:
            raise ValueError('unknown metric kind')
        if not isinstance(row['label'], str) or len(row['label']) > 256:
            raise ValueError('invalid label')
        row['count'] = str(row['count'])
        if not row['count'].isascii() or not row['count'].isdigit():
            raise ValueError('invalid count')
        for key in ('first_slot', 'last_slot', 'first_block_time', 'last_block_time'):
            row[key] = None if row[key] is None else int(row[key])
            if row[key] is not None and row[key] < 0:
                raise ValueError('negative source time/slot')
    snapshot = dict(schema_version=1, exported_at_unix_ms=time.time_ns() // 1_000_000,
                    catalog_at=data.get('catalogAt'), decoder_version=data.get('decoderVersion'),
                    acceptance=data.get('acceptance'), rows=rows)
    encoded = json.dumps(snapshot, allow_nan=False).encode()
    if len(encoded) > 1_048_576:
        raise ValueError('snapshot exceeds 1 MiB')
    output = Path(output)
    output.parent.mkdir(parents=True, exist_ok=True)
    name = None
    try:
        with tempfile.NamedTemporaryFile(dir=output.parent, delete=False) as handle:
            name = handle.name
            handle.write(encoded)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(name, output)
    finally:
        if name and os.path.exists(name):
            os.unlink(name)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True)
    parser.add_argument('command', nargs=argparse.REMAINDER,
                        help='decoder argv after --; e.g. solos-data decoder')
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ['--'] else args.command
    if not command:
        parser.error('decoder command required after --')
    export(command, args.output)
