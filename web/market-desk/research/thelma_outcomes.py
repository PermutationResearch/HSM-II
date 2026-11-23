"""Collect matched daily-bar proxies without modifying THELMA's decision ledger."""
import json
import os
import shutil
import sys
import tempfile
from datetime import date, datetime, timedelta, timezone
from pathlib import Path

GENERATOR = 'market-desk-thelma-outcomes/v1'
MAX_SYMBOLS = 8
MAX_INPUT_BYTES = 20_000_000


def identity(row):
    values = (row.get('decision_id'), row.get('symbol'), row.get('decision_at'))
    if not all(isinstance(value, str) and value for value in values):
        return None
    try:
        stamp = datetime.fromisoformat(values[2].replace('Z', '+00:00'))
    except ValueError:
        return None
    if stamp.tzinfo is None or not all(c.isalnum() or c in '.-' for c in values[1]) or len(values[1]) > 16:
        return None
    return values


def read_json(path):
    if path.stat().st_size > MAX_INPUT_BYTES:
        raise ValueError('Research input exceeds 20 MB')
    return json.loads(path.read_text())


def fetch_bar(symbol, now):
    import yfinance
    from invest.engine.research_prices import research_daily_bar
    history = yfinance.Ticker(symbol).history(period='5d', auto_adjust=True, timeout=10)
    return research_daily_bar(history, datetime.now(timezone.utc))


def collect(ledger, output, now, *, fetch=fetch_bar, min_free=3 * 1024**3, clock=lambda: datetime.now(timezone.utc)):
    from invest.engine.research_prices import collect_research_outcomes
    ledger, output = Path(ledger), Path(output)
    if now.tzinfo is None:
        raise ValueError('Observation time must include a timezone')
    now = now.astimezone(timezone.utc)
    data = read_json(ledger)
    if not isinstance(data.get('decisions'), list):
        raise ValueError('Invalid THELMA decision ledger')
    sidecar = read_json(output) if output.exists() else {'generated_by': GENERATOR, 'decisions': []}
    if sidecar.get('generated_by') != GENERATOR or not isinstance(sidecar.get('decisions'), list):
        raise ValueError('Outcome file is not owned by this collector')
    old = {identity(row): row for row in sidecar['decisions'] if identity(row)}
    seen, duplicates, invalid_identities = set(), set(), 0
    for row in data['decisions']:
        key = identity(row)
        if key is None:
            invalid_identities += 1
        elif key in seen:
            duplicates.add(key)
        else:
            seen.add(key)
    readiness = {'decision_rows': len(data['decisions']), 'invalid_identities': invalid_identities,
                 'duplicate_identities': len(duplicates), 'valid_identities': len(seen - duplicates)}
    candidates = []
    for row in data['decisions']:
        key = identity(row)
        if not key or key in duplicates or row.get('outcome') or datetime.fromisoformat(key[2].replace('Z', '+00:00')).astimezone(timezone.utc).date() >= now.date():
            continue
        state = old.get(key, {})
        if state.get('outcome'):
            continue
        entry = state.get('research_prices', {}).get('entry', {}).get('bar_date')
        try:
            if entry and date.fromisoformat(entry) + timedelta(days=21) > now.date():
                continue
        except ValueError:
            continue
        candidates.append((key, state))
    pending_symbols = sorted({key[1].upper() for key, _ in candidates})
    retry_window = now.date().toordinal() * 24 + now.hour
    start = (retry_window * MAX_SYMBOLS) % len(pending_symbols) if pending_symbols else 0
    symbols = (pending_symbols[start:] + pending_symbols[:start])[:MAX_SYMBOLS]
    if not symbols:
        status = 'no_eligible_decisions' if data['decisions'] and not readiness['valid_identities'] else 'no_due_decisions'
        return {'status': status, 'entries': 0, **readiness}
    parent = output.parent
    while not parent.exists() and parent != parent.parent:
        parent = parent.parent
    if shutil.disk_usage(parent).free < min_free:
        return {'status': 'paused_low_disk', 'entries': 0, **readiness}
    prices, failures = {}, []
    for symbol in sorted(set(symbols + ['SPY'])):
        try:
            bar = fetch(symbol, now)
            if bar:
                prices[symbol] = {'research_daily_bar': bar}
            else:
                failures.append(symbol)
        except Exception:
            failures.append(symbol)
    received_at = clock()
    if received_at.tzinfo is None or received_at < now:
        raise ValueError('Collection completion time must be aware and no earlier than its start')
    updated, attempted = 0, 0
    for key, state in candidates:
        if key[1].upper() not in symbols:
            continue
        attempted += 1
        record = {'decision_id': key[0], 'symbol': key[1], 'decision_at': key[2]}
        if state.get('research_prices'):
            record['research_prices'] = state['research_prices']
        before = json.dumps(record, sort_keys=True)
        collect_research_outcomes([record], prices, observed_at=received_at)
        if json.dumps(record, sort_keys=True) != before:
            old[key] = record
            updated += 1
    if updated:
        output.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        body = {'generated_by': GENERATOR, 'decisions': list(old.values())}
        fd, tmp = tempfile.mkstemp(prefix='.thelma-outcomes-', dir=output.parent)
        try:
            with os.fdopen(fd, 'w') as stream:
                os.fchmod(stream.fileno(), 0o600)
                json.dump(body, stream, separators=(',', ':'), allow_nan=False)
            os.replace(tmp, output)
        finally:
            if os.path.exists(tmp):
                os.unlink(tmp)
    remaining = len(pending_symbols) - len(symbols)
    unprocessed = attempted - updated
    return {'status': 'partial' if failures or unprocessed else 'catching_up' if remaining else 'ok', 'entries': updated, 'attempted_decisions': attempted, 'unprocessed_decisions': unprocessed, 'symbols': len(symbols), 'failed_symbols': failures, 'remaining_symbols': remaining, **readiness}


if __name__ == '__main__':
    project = Path(os.environ.get('THELMA_RESEARCH_PROJECT', str(Path.home() / 'alloiq-replica')))
    sys.path.insert(0, str(project))
    ledger = Path(os.environ.get('THELMA_RESEARCH_LEDGER', str(project / 'data/state/decision_ledger.json')))
    output = Path(os.environ.get('THELMA_RESEARCH_OUTCOMES', str(Path.home() / '.market-desk/thelma-outcomes.json')))
    try:
        print(json.dumps(collect(ledger, output, datetime.now(timezone.utc))))
    except Exception as error:
        print(json.dumps({'status': 'error', 'error': str(error)[:300]}), file=sys.stderr)
        sys.exit(1)
