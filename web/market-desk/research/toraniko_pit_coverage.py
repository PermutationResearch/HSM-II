#!/usr/bin/env python3
"""Audit historical reference coverage. Snapshot dates are not publication times."""
import argparse
import io
import json
from datetime import date, datetime, timedelta
from zipfile import ZipFile

import polars as pl


PRE2022 = 'sp500-scraper-main/wikipedia/sp500/parquet/pre20221101.parquet'
CSV_ROOT = 'sp500-scraper-main/wikipedia/sp500/csv/'


def audit_day(memberships, snapshots, day, lag_days=2):
    """Compare effective membership to a lagged reference snapshot, without asserting PIT."""
    cutoff = day - timedelta(days=lag_days)
    active = memberships.filter(
        (pl.col('start') <= datetime.combine(day, datetime.min.time()))
        & (pl.col('end').is_null() | (pl.col('end') > datetime.combine(day, datetime.min.time())))
    )
    if active['ticker'].n_unique() != active.height:
        raise ValueError('Duplicate active membership labels')
    dates = [d for d in snapshots if d <= cutoff]
    if not dates:
        return {'date': day.isoformat(), 'snapshot_date': None, 'members': active.height, 'matched': 0}
    chosen = max(dates)
    latest = snapshots[chosen]
    if latest['Symbol'].n_unique() != latest.height:
        raise ValueError('Duplicate symbols in reference snapshot')
    matched = active.join(latest, left_on='ticker', right_on='Symbol', how='inner')
    return {
        'date': day.isoformat(), 'snapshot_date': chosen.isoformat(),
        'members': active.height, 'matched': matched.height,
        'sector_present': matched['GICS Sector'].is_not_null().sum(),
        'cik_present': matched['CIK'].is_not_null().sum(),
    }


def load_snapshots(archive_path, days, lag_days=2):
    """Load only the relevant Wikipedia snapshots from the pinned archive."""
    with ZipFile(archive_path) as archive:
        old = pl.read_parquet(io.BytesIO(archive.read(PRE2022))).select('date', 'Symbol', 'GICS Sector', 'CIK')
        snapshots = {key[0]: frame.drop('date') for key, frame in old.partition_by('date', as_dict=True).items()}
        names = {}
        for item in archive.namelist():
            if item.startswith(CSV_ROOT) and item.endswith('.csv'):
                try:
                    stamp = datetime.strptime(item[len(CSV_ROOT):-4], '%Y%m%d').date()
                except ValueError:
                    continue
                names[stamp] = item
        for day in days:
            usable = [d for d in names if d <= day - timedelta(days=lag_days)]
            if not usable:
                continue
            d = max(usable)
            if d not in snapshots:
                frame = pl.read_csv(io.BytesIO(archive.read(names[d])), infer_schema_length=0)
                snapshots[d] = frame.select('Symbol', 'GICS Sector', 'CIK')
        return snapshots


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--archive', required=True)
    parser.add_argument('--membership', required=True)
    parser.add_argument('--dates', nargs='+', required=True)
    args = parser.parse_args()
    days = [date.fromisoformat(d) for d in args.dates]
    snapshots = load_snapshots(args.archive, days)
    membership = pl.read_parquet(args.membership)
    result = {
        'source': 'riazarbi/sp500-scraper Wikipedia archive + Johnbrick123/sp500-data membership',
        'snapshot_lag_calendar_days': 2,
        'backtest_ready': False,
        'note': 'Dates are snapshot labels, not verified publication times. A two-day lag is an audit assumption, not evidence of availability. Reconstructed membership and current revised prices also need verification. Direct symbol matching omits renamed or unmatched identities.',
        'samples': [audit_day(membership, snapshots, day) for day in days],
    }
    print(json.dumps(result, indent=2))


if __name__ == '__main__':
    main()
