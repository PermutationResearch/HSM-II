"""Experimental, fail-closed Toraniko residual study using timestamped input vintages.

Input is an explicit contract, not an adapter for the existing revised free datasets.
Each observed bar and reference revision needs a UTC known_at timestamp. Signals are
formed only after a session close; hypothetical fills occur at later closes. Prices
must be as-traded, and execution intervals must be certified free of corporate actions.
This is an illustrative paper calculation, not a broker execution or a validated feed.
"""
from datetime import datetime, timezone
import math

import numpy as np
import polars as pl
from toraniko.model import estimate_factor_returns


def _time(value, field):
    if not isinstance(value, str) or not value.endswith('Z'):
        raise ValueError(f'{field} must be a UTC timestamp ending in Z')
    try:
        parsed = datetime.fromisoformat(value[:-1] + '+00:00')
    except ValueError as exc:
        raise ValueError(f'{field} must be a valid UTC timestamp') from exc
    return parsed.astimezone(timezone.utc)


def _latest(events, cutoff, effective_limit, key):
    eligible = [e for e in events if e['_known'] <= cutoff and e['_effective'] <= effective_limit and key(e)]
    if not eligible:
        return None
    ordered = sorted(eligible, key=lambda e: (e['_effective'], e['_known']))
    if len(ordered) > 1 and (ordered[-1]['_effective'], ordered[-1]['_known']) == (ordered[-2]['_effective'], ordered[-2]['_known']):
        raise ValueError('Ambiguous revisions with the same effective and known time')
    return ordered[-1]


def study(*, sessions, bars, references, universes, decision_at, result_as_of, costs_bps, basket_size=1):
    """Compute one post-close contrarian residual signal and next-close paper return.

    sessions: scheduled UTC close timestamps, including six prior and two later closes.
    bars: {security_id, symbol, close_at, known_at, close, action_free}; revisions retain known_at.
    references: {security_id, symbol, effective_at, known_at, member, sector, market_cap}.
    universes: separately sourced complete snapshots {source, effective_at, known_at,
      members: [{security_id, symbol}]}; the caller must substantiate completeness and timing.
    result_as_of: vintage cutoff for the entry and exit close prices. action_free=True
      certifies no split/dividend or other corporate action affecting each priced bar.
    The signal uses only observations known by decision_at; entry is the next close,
    exit is the close after that. A fixed cost in bps of entry-normalized gross notional is charged each way.
    Missing input, non-trading bars and corporate actions are refused, never imputed.
    """
    decision = _time(decision_at, 'decision_at')
    result_cutoff = _time(result_as_of, 'result_as_of')
    if isinstance(costs_bps, bool) or not isinstance(costs_bps, (float, int)) or not math.isfinite(costs_bps) or costs_bps < 0:
        raise ValueError('costs_bps must be a nonnegative finite number')
    if not isinstance(basket_size, int) or isinstance(basket_size, bool) or basket_size < 1:
        raise ValueError('basket_size must be a positive integer')
    times = [_time(s, 'session close') for s in sessions]
    if len(times) < 9 or times != sorted(set(times)):
        raise ValueError('sessions must contain at least nine distinct ordered UTC closes')
    prior = [i for i, t in enumerate(times) if t < decision]
    if not prior or prior[-1] < 6 or prior[-1] + 2 >= len(times):
        raise ValueError('six previous and two later scheduled closes are required')
    i = prior[-1]
    entry, exit_ = times[i + 1], times[i + 2]
    if entry <= decision:
        raise ValueError('The next entry close must be strictly after decision_at')
    if result_cutoff < exit_:
        raise ValueError('result_as_of must be at or after the exit close')
    indexed = []
    for item in bars:
        e = dict(item)
        e['_effective'] = _time(e.get('close_at'), 'bar close_at')
        e['_known'] = _time(e.get('known_at'), 'bar known_at')
        if e['_known'] < e['_effective']:
            raise ValueError('A completed bar cannot be known before its close')
        if not isinstance(e.get('security_id'), str) or not e['security_id'].strip():
            raise ValueError('Every bar needs a stable security_id')
        if not isinstance(e.get('symbol'), str) or not e['symbol']:
            raise ValueError('Every bar needs a symbol')
        if isinstance(e.get('close'), bool) or not isinstance(e.get('close'), (int, float)) or not math.isfinite(e['close']) or e['close'] <= 0:
            raise ValueError('Every bar needs a positive finite as-traded close')
        if not isinstance(e.get('action_free'), bool):
            raise ValueError('Every bar needs explicit corporate-action coverage')
        indexed.append(e)
    ref = []
    for item in references:
        e = dict(item)
        e['_effective'] = _time(e.get('effective_at'), 'reference effective_at')
        e['_known'] = _time(e.get('known_at'), 'reference known_at')
        if not isinstance(e.get('security_id'), str) or not e['security_id'].strip():
            raise ValueError('Every reference needs a stable security_id')
        if not isinstance(e.get('symbol'), str) or not e['symbol'] or not isinstance(e.get('member'), bool):
            raise ValueError('Every reference needs a symbol and explicit membership state')
        if e['member'] and (not isinstance(e.get('sector'), str) or not e['sector'] or isinstance(e.get('market_cap'), bool) or not isinstance(e.get('market_cap'), (int, float)) or not math.isfinite(e['market_cap']) or e['market_cap'] <= 0):
            raise ValueError('Every member needs a sector and positive finite market cap')
        ref.append(e)

    snapshots = []
    for item in universes:
        e = dict(item)
        e['_effective'] = _time(e.get('effective_at'), 'universe effective_at')
        e['_known'] = _time(e.get('known_at'), 'universe known_at')
        if not isinstance(e.get('source'), str) or not e['source'].strip():
            raise ValueError('Every universe snapshot needs a source')
        if not isinstance(e.get('members'), list) or not e['members']:
            raise ValueError('Every universe snapshot needs a complete nonempty members list')
        members = e['members']
        if any(not isinstance(m, dict) or not isinstance(m.get('security_id'), str) or not m['security_id'].strip()
               or not isinstance(m.get('symbol'), str) or not m['symbol'].strip() for m in members):
            raise ValueError('Every universe member needs a stable security_id and symbol')
        if len({m['security_id'] for m in members}) != len(members) or len({m['symbol'] for m in members}) != len(members):
            raise ValueError('Duplicate security_id or symbol in universe snapshot')
        snapshots.append(e)

    def get_bar(security_id, close, cutoff):
        found = _latest(indexed, cutoff, close, lambda e: e['security_id'] == security_id and e['_effective'] == close)
        if not found:
            raise ValueError(f'Missing known bar for {security_id} at {close.isoformat()}')
        if not found['action_free']:
            raise ValueError(f'Corporate action or untradeable bar for {security_id} at {close.isoformat()}')
        return found['close']

    # A reference published after the return interval starts may not describe an exposure
    # available beforehand. The factor fit itself is observed after the signal close.
    exposure_cutoff = times[i - 1]
    universe = _latest(snapshots, exposure_cutoff, exposure_cutoff, lambda e: True)
    if not universe:
        raise ValueError('No universe snapshot known by the exposure cutoff')
    records = []
    for member in sorted(universe['members'], key=lambda m: m['security_id']):
        security_id, symbol = member['security_id'], member['symbol']
        state = _latest(ref, exposure_cutoff, exposure_cutoff, lambda e: e['security_id'] == security_id)
        if not state:
            raise ValueError(f'Missing known reference for universe member {security_id}')
        if not state['member'] or state['symbol'] != symbol:
            raise ValueError(f'Inconsistent reference for universe member {security_id}')
        history = [get_bar(security_id, t, decision) for t in times[i - 6:i + 1]]
        records.append({'security_id': security_id, 'symbol': symbol, 'sector': state['sector'], 'market_cap': state['market_cap'],
                        'asset_returns': 100 * (history[-1] / history[-2] - 1),
                        'momentum': history[-2] / history[0] - 1})
    sectors = sorted({r['sector'] for r in records})
    if len(records) < max(8, 2 * basket_size, len(sectors) + 2) or len(sectors) < 2:
        raise ValueError('Insufficient timestamped members or sectors for the factor fit')
    momentum = np.array([r['momentum'] for r in records])
    scale = float(np.std(momentum))
    if not math.isfinite(scale) or scale == 0:
        raise ValueError('Momentum has no cross-sectional variation')
    date_label = times[i].date().isoformat()
    base = pl.DataFrame(records).with_columns(pl.lit(date_label).alias('date'))
    styles = base.select('date', 'symbol').with_columns(pl.Series('MOM5', (momentum - float(np.mean(momentum))) / scale))
    sector_df = base.select('date', 'symbol', 'sector').with_columns(
        *[(pl.col('sector') == sector).cast(pl.Float64).alias(sector) for sector in sectors]
    ).drop('sector')
    _, residuals = estimate_factor_returns(base.select('date', 'symbol', 'asset_returns'), base.select('date', 'symbol', 'market_cap'), sector_df, styles, winsor_factor=None, residualize_styles=True)
    fit = residuals.row(0, named=True)
    ranked = sorted(((r['symbol'], float(fit[r['symbol']])) for r in records), key=lambda x: (x[1], x[0]))
    if any(not math.isfinite(v) for _, v in ranked):
        raise ValueError('Non-finite residual')
    legs = [(symbol, 1) for symbol, _ in ranked[:basket_size]] + [(symbol, -1) for symbol, _ in ranked[-basket_size:]]
    identities = {row['symbol']: row['security_id'] for row in records}
    rows = []
    for symbol, direction in legs:
        entry_close = get_bar(identities[symbol], entry, result_cutoff)
        exit_close = get_bar(identities[symbol], exit_, result_cutoff)
        gross = direction * (exit_close / entry_close - 1)
        rows.append({'security_id': identities[symbol], 'symbol': symbol, 'side': 'long' if direction == 1 else 'short', 'entry_close': entry_close,
                     'exit_close': exit_close, 'gross_return': gross})
    # Equal long and short dollar weights; cost is charged on entry and exit gross notional.
    gross_return = sum(row['gross_return'] for row in rows) / len(rows)
    round_trip_cost = 2 * costs_bps / 10_000
    return {'kind': 'toraniko_pit_paper_study', 'decision_at': decision_at,
            'signal_close': sessions[i], 'entry_close': sessions[i + 1], 'exit_close': sessions[i + 2],
            'result_as_of': result_as_of, 'universe_source': universe['source'], 'universe_known_at': universe['known_at'],
            'residuals': [{'security_id': identities[s], 'symbol': s, 'residual_pct': r} for s, r in ranked],
            'positions': rows, 'gross_return': gross_return, 'round_trip_cost': round_trip_cost,
            'net_return': gross_return - round_trip_cost, 'backtest_ready': False,
            'note': 'Illustrative single-cycle close-price proxy with explicit costs; no spread, borrow, financing, taxes, independently verified universe completeness or validated input vintage. Not an execution or deployable strategy.'}
