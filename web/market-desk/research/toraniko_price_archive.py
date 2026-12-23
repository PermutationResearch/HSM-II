#!/usr/bin/env python3
"""Read observed daily price archives after checking their retained Git provenance.

A commit timestamp is the archive's recorded time, not an independently attested
publication timestamp. Identity, corporate actions and executable fills are not supplied.
"""
import argparse
import csv
from datetime import date, datetime, timezone
import hashlib
import io
import json
import math
import os
from pathlib import Path
import re
import subprocess
import tarfile
import zipfile

FILE = re.compile(r'^2017/(2017\d{4})\.tar\.gz$')
SYMBOL = re.compile(r'^[A-Z0-9][A-Z0-9.\-^=]{0,19}$')
ROOT = 'pystock-data-gh-pages/'


def utc(value):
    try:
        parsed = datetime.fromisoformat(value.replace('Z', '+00:00'))
    except (TypeError, ValueError, AttributeError) as exc:
        raise ValueError('known_before must be an ISO timestamp with a UTC offset') from exc
    if parsed.tzinfo is None or parsed.utcoffset() is None:
        raise ValueError('known_before must include a timezone')
    return parsed.astimezone(timezone.utc)


def git(repo, *args):
    env = dict(os.environ, GIT_NO_LAZY_FETCH='1', GIT_OPTIONAL_LOCKS='0')
    result = subprocess.run(['git', '-C', str(repo), *args], check=True, capture_output=True, text=True, env=env, timeout=30)
    return result.stdout


def archive_index(repo):
    """Only accept files with exactly one recorded addition and an intact HEAD blob."""
    entries = {}
    for line in git(repo, 'ls-tree', '-r', 'HEAD', '--', '2017').splitlines():
        head, path = line.split('\t', 1)
        if FILE.fullmatch(path):
            mode, kind, digest = head.split()
            if mode != '100644' or kind != 'blob' or not re.fullmatch(r'[0-9a-f]{40}', digest):
                raise ValueError('Unsupported archive tree entry')
            entries[path] = {'blob': digest, 'changes': []}
    current = None
    for line in git(repo, 'log', '--format=COMMIT:%H:%cI', '--name-status', '--', '2017').splitlines():
        if line.startswith('COMMIT:'):
            _, commit, stamp = line.split(':', 2)
            current = (commit, utc(stamp))
        elif '\t' in line:
            status, path = line.split('\t', 1)
            if path in entries:
                if not current:
                    raise ValueError('Archive commit history is incomplete')
                entries[path]['changes'].append((status, *current))
    for path, entry in entries.items():
        if len(entry['changes']) != 1 or entry['changes'][0][0] != 'A':
            raise ValueError(f'Archive revision history is ambiguous: {path}')
        _, entry['commit'], entry['recorded_at'] = entry.pop('changes')[0]
    if not entries:
        raise ValueError('No 2017 archive files in the retained Git tree')
    return entries


def read_archive(*, archive, history, symbols, start, end, known_before, limit=100):
    if not symbols or len(symbols) > 20 or any(not isinstance(s, str) or not SYMBOL.fullmatch(s) for s in symbols):
        raise ValueError('Provide 1 to 20 uppercase stock symbols')
    if len(set(symbols)) != len(symbols):
        raise ValueError('Duplicate requested symbols')
    lo, hi, cutoff = date.fromisoformat(start), date.fromisoformat(end), utc(known_before)
    if lo.year != 2017 or hi.year != 2017 or lo > hi:
        raise ValueError('Provide ordered dates within 2017')
    if not isinstance(limit, int) or isinstance(limit, bool) or not 1 <= limit <= 500:
        raise ValueError('Limit must be between 1 and 500')
    index = archive_index(history)
    selected = sorted((path, info) for path, info in index.items()
                      if lo <= datetime.strptime(FILE.fullmatch(path)[1], '%Y%m%d').date() <= hi
                      and info['recorded_at'] <= cutoff)
    rows = []
    wanted = set(symbols)
    with zipfile.ZipFile(archive) as source:
        names = source.namelist()
        for path, info in selected:
            name = ROOT + path
            if names.count(name) != 1:
                raise ValueError(f'Archive member missing or duplicated: {path}')
            zinfo = source.getinfo(name)
            if zinfo.file_size > 10_000_000:
                raise ValueError('Archive snapshot exceeds supported size')
            data = source.read(zinfo)
            actual = hashlib.sha1(f'blob {len(data)}\0'.encode() + data).hexdigest()
            if actual != info['blob']:
                raise ValueError(f'Archive snapshot does not match Git blob: {path}')
            day = datetime.strptime(FILE.fullmatch(path)[1], '%Y%m%d').date()
            if info['recorded_at'].date() < day:
                raise ValueError('Archive commit precedes its dated session')
            with tarfile.open(fileobj=io.BytesIO(data), mode='r:gz') as bundle:
                members = [m for m in bundle.getmembers() if m.name == 'prices.csv' and m.isfile()]
                if len(members) != 1 or members[0].size > 20_000_000:
                    raise ValueError('Snapshot must contain one bounded prices.csv')
                stream = bundle.extractfile(members[0])
                if stream is None:
                    raise ValueError('Cannot read snapshot prices')
                seen = {}
                for row in csv.DictReader(io.TextIOWrapper(stream, encoding='utf-8', newline='')):
                    if row.get('symbol') not in wanted or row.get('date') != day.isoformat():
                        continue
                    symbol = row['symbol']
                    if symbol in seen and seen[symbol] != row:
                        raise ValueError(f'Conflicting duplicate price: {symbol} {day}')
                    seen[symbol] = row
                for symbol, row in sorted(seen.items()):
                    try:
                        close = float(row['close'])
                    except (KeyError, TypeError, ValueError) as exc:
                        raise ValueError(f'Invalid close: {symbol} {day}') from exc
                    if not math.isfinite(close) or close <= 0:
                        raise ValueError(f'Invalid close: {symbol} {day}')
                    rows.append({'symbol': symbol, 'date': day.isoformat(), 'close': close,
                                 'recorded_at': info['recorded_at'].isoformat().replace('+00:00', 'Z'),
                                 'commit': info['commit'], 'blob': info['blob']})
    return {'kind': 'toraniko_price_archive', 'source': 'pystock-data Git archive, Yahoo Finance',
            'source_url': 'https://github.com/eliangcs/pystock-data', 'license': 'CC BY-SA 4.0',
            'symbols': symbols, 'from': start, 'to': end, 'known_before': cutoff.isoformat().replace('+00:00', 'Z'),
            'rows': rows[:limit], 'total_matching': len(rows), 'truncated': len(rows) > limit,
            'backtest_ready': False,
            'note': 'Git commit times are recorded archive times, not independently attested publication times. Only the same-date file for each session is read; later archives that may revise that session are not included. Snapshot closes and tickers have not been fully validated as as-traded or stable identities; corporate actions, missing sessions, delistings and executable fills are not established. Not approved for backtests.'}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--archive', type=Path, required=True)
    parser.add_argument('--history', type=Path, required=True)
    parser.add_argument('--symbols', nargs='+', required=True)
    parser.add_argument('--from', dest='start', required=True)
    parser.add_argument('--to', dest='end', required=True)
    parser.add_argument('--known-before', required=True)
    parser.add_argument('--limit', type=int, default=100)
    args = parser.parse_args()
    print(json.dumps(read_archive(**vars(args)), allow_nan=False, separators=(',', ':')))


if __name__ == '__main__':
    main()
