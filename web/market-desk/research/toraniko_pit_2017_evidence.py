#!/usr/bin/env python3
"""Audit a dated Wikipedia roster and SEC filing facts; not a backtest adapter.

The SEC company-facts response is retrieved today and does not contain historical
price vintages or verified publication instants. Filing dates are retained verbatim;
this audit never invents `known_at` timestamps or asserts corporate-action coverage.
"""
import argparse
from datetime import datetime, timedelta, timezone
from html.parser import HTMLParser
import json
import math
import re
from pathlib import Path


class _RosterParser(HTMLParser):
    def __init__(self):
        super().__init__()
        self.active = self.finished = False
        self.row = self.cell = None
        self.rows = []

    def handle_starttag(self, tag, attrs):
        if tag == 'table' and not self.finished and 'wikitable sortable' in dict(attrs).get('class', ''):
            self.active = True
        elif self.active and tag == 'tr':
            self.row = []
        elif self.active and tag in ('td', 'th') and self.row is not None:
            self.cell = []

    def handle_data(self, data):
        if self.cell is not None:
            self.cell.append(data)

    def handle_endtag(self, tag):
        if self.active and tag in ('td', 'th') and self.cell is not None:
            self.row.append(''.join(self.cell).strip())
            self.cell = None
        elif self.active and tag == 'tr' and self.row is not None:
            self.rows.append(self.row)
            self.row = None
        elif self.active and tag == 'table':
            self.active, self.finished = False, True


def _utc(value):
    if not isinstance(value, str) or not value.endswith('Z'):
        raise ValueError('Expected a UTC timestamp ending in Z')
    return datetime.fromisoformat(value[:-1] + '+00:00').astimezone(timezone.utc)


def _acceptance(submissions_dir, cik, fact, decision):
    """Match the original accession in the SEC submission index, without assuming publication time."""
    if submissions_dir is None:
        return {'acceptance_status': 'not_checked'}
    root = Path(submissions_dir)
    name = f'CIK{cik}.json'
    path = root / name
    if not path.is_file():
        return {'acceptance_status': 'submission_index_unavailable'}
    index = json.loads(path.read_text())
    if str(index.get('cik', '')).zfill(10) != cik:
        raise ValueError('SEC submissions CIK mismatch')
    filings = index.get('filings', {})
    chunks = [(name, filings.get('recent', {}))]
    for entry in filings.get('files', []):
        filename = entry.get('name', '')
        if entry.get('filingFrom', '') <= fact['filed'] <= entry.get('filingTo', ''):
            if not re.fullmatch(rf'CIK{cik}-submissions-\d+\.json', filename):
                raise ValueError('Unsupported SEC submissions archive filename')
            archive = root / filename
            if archive.is_file():
                chunks.append((filename, json.loads(archive.read_text())))
    matches = []
    for filename, rows in chunks:
        accessions = rows.get('accessionNumber', [])
        dates, stamps = rows.get('filingDate', []), rows.get('acceptanceDateTime', [])
        if not (len(accessions) == len(dates) == len(stamps)):
            raise ValueError('SEC submissions arrays have inconsistent lengths')
        for i, accn in enumerate(accessions):
            if accn == fact['accn']:
                if dates[i] != fact['filed']:
                    raise ValueError('SEC filing date disagrees with company-facts')
                accepted = _utc(stamps[i])
                matches.append((stamps[i], filename, accepted))
    if not matches:
        return {'acceptance_status': 'accession_not_found'}
    if len({row[0] for row in matches}) != 1:
        raise ValueError('Conflicting acceptance timestamps for SEC accession')
    stamp, filename, accepted = min(matches)
    return {'acceptance_status': 'accepted_before_decision' if accepted < decision else 'accepted_after_decision',
            'acceptance_at': stamp, 'acceptance_index': filename}


def audit(*, parsed_revision, revision_metadata, facts_dir, decision_at, sample_size=12, max_shares_age_days=365, submissions_dir=None):
    """Report SEC share-count coverage for a predetermined alphabetic roster sample."""
    decision = _utc(decision_at)
    parsed = parsed_revision['parse']
    pages = list(revision_metadata['query']['pages'].values())
    if len(pages) != 1 or len(pages[0].get('revisions', [])) != 1:
        raise ValueError('Expected one Wikipedia revision and one page')
    revision = pages[0]['revisions'][0]
    if revision['revid'] != parsed['revid'] or pages[0]['pageid'] != parsed['pageid']:
        raise ValueError('Wikipedia revision metadata does not match parsed content')
    timestamp = _utc(revision['timestamp'])
    if timestamp >= decision:
        raise ValueError('Wikipedia revision is not available before the decision')
    if isinstance(sample_size, bool) or not isinstance(sample_size, int) or sample_size < 1:
        raise ValueError('sample_size must be a positive integer')
    parser = _RosterParser()
    parser.feed(parsed['text']['*'])
    expected = ['Ticker symbol', 'Security', 'SEC filings', 'GICS Sector', 'GICS Sub Industry', 'Address of Headquarters', 'Date first added', 'CIK']
    if not parser.rows or parser.rows[0] != expected:
        raise ValueError('Unsupported roster table schema')
    rows = parser.rows[1:]
    if any(len(row) != 8 or not row[0] or not row[3] or not row[7].isdigit() for row in rows):
        raise ValueError('Incomplete roster identity or sector')
    if len({row[0] for row in rows}) != len(rows):
        raise ValueError('Duplicate roster symbol')
    rows.sort(key=lambda row: row[0])
    if len(rows) < sample_size:
        raise ValueError('Roster has fewer members than requested')
    if isinstance(max_shares_age_days, bool) or not isinstance(max_shares_age_days, int) or max_shares_age_days < 1:
        raise ValueError('max_shares_age_days must be a positive integer')
    cutoff = (decision.date() - timedelta(days=2)).isoformat()
    oldest = (decision.date() - timedelta(days=max_shares_age_days)).isoformat()
    sample = []
    for row in rows[:sample_size]:
        symbol, sector, cik = row[0], row[3], row[7].zfill(10)
        record = {'symbol': symbol, 'sector': sector, 'issuer_cik': cik, 'shares_fact': None}
        path = Path(facts_dir) / f'{cik}.json'
        if not path.is_file():
            record['status'] = 'company_facts_unavailable'
            sample.append(record)
            continue
        data = json.loads(path.read_text())
        if str(data.get('cik', '')).zfill(10) != cik:
            raise ValueError(f'SEC CIK mismatch for {symbol}')
        facts = data.get('facts', {}).get('dei', {}).get('EntityCommonStockSharesOutstanding', {}).get('units', {}).get('shares', [])
        eligible = [fact for fact in facts if fact.get('filed', '') <= cutoff and fact.get('end', '') <= cutoff
                    and fact.get('filed') and fact.get('end') and fact.get('accn') and fact['end'] >= oldest
                    and isinstance(fact.get('val'), (int, float)) and not isinstance(fact.get('val'), bool) and math.isfinite(fact['val']) and fact['val'] > 0]
        if not eligible:
            record['status'] = 'as_filed_shares_unavailable'
        else:
            latest = max((f['end'], f['filed']) for f in eligible)
            tied = [f for f in eligible if (f['end'], f['filed']) == latest]
            if len({f['val'] for f in tied}) != 1:
                record['status'] = 'ambiguous_same_day_share_values'
            else:
                fact = min(tied, key=lambda f: f['accn'])
                record.update(status='available_in_current_companyfacts', shares_fact={k: fact[k] for k in ('end', 'filed', 'accn', 'val')})
                record.update(_acceptance(submissions_dir, cik, fact, decision))
        sample.append(record)
    return {'kind': 'toraniko_2017_reference_evidence_audit', 'wiki_revision': parsed['revid'],
            'wiki_revision_timestamp': revision['timestamp'], 'decision_at': decision_at,
            'filing_date_cutoff': cutoff, 'shares_period_oldest': oldest, 'roster_members': len(rows), 'sample_rule': f'First {sample_size} alphabetically by archived ticker',
            'sample': sample, 'backtest_ready': False,
            'note': 'Wikipedia revision time is recorded; filing dates come from the current SEC company-facts response. An SEC acceptance timestamp is not proof of the time the filing became public. The two-calendar-day filing cutoff and share age limit are audit assumptions, not verified publication instants or current capitalization. CIK identifies an issuer, not necessarily a unique security. Market-cap class mapping, corporate-action completeness and historical source vintages remain unverified.'}


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--parsed-revision', required=True)
    p.add_argument('--revision-metadata', required=True)
    p.add_argument('--facts-dir', required=True)
    p.add_argument('--decision-at', required=True)
    p.add_argument('--submissions-dir')
    p.add_argument('--sample-size', type=int, default=12)
    args = p.parse_args()
    result = audit(parsed_revision=json.loads(Path(args.parsed_revision).read_text()),
                   revision_metadata=json.loads(Path(args.revision_metadata).read_text()), facts_dir=args.facts_dir,
                   decision_at=args.decision_at, sample_size=args.sample_size, submissions_dir=args.submissions_dir)
    print(json.dumps(result, indent=2, allow_nan=False))


if __name__ == '__main__':
    main()
