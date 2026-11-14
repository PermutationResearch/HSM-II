"""The 2017 reference audit preserves dates and refuses future or unmatched evidence."""
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

path = Path(__file__).resolve().parents[1] / 'research' / 'toraniko_pit_2017_evidence.py'
spec = importlib.util.spec_from_file_location('toraniko_pit_2017_evidence', path)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


def fixture():
    header = ['Ticker symbol', 'Security', 'SEC filings', 'GICS Sector', 'GICS Sub Industry', 'Address of Headquarters', 'Date first added', 'CIK']
    def tr(values):
        return '<tr>' + ''.join('<td>' + v + '</td>' for v in values) + '</tr>'
    html = '<table class="wikitable sortable">' + tr(header) + tr(['AAA', 'A', 'reports', 'Health Care', 'H', 'H', '', '1']) + tr(['BBB', 'B', 'reports', 'Technology', 'T', 'T', '', '2']) + '</table>'
    parsed = {'parse': {'pageid': 42, 'revid': 99, 'text': {'*': html}}}
    metadata = {'query': {'pages': {'42': {'pageid': 42, 'revisions': [{'revid': 99, 'timestamp': '2017-01-09T19:50:51Z'}]}}}}
    return parsed, metadata


class AuditTest(unittest.TestCase):
    def test_reports_available_and_missing_shares_without_leaking_later_filing(self):
        parsed, metadata = fixture()
        with tempfile.TemporaryDirectory() as tmp:
            data = {'cik': 1, 'facts': {'dei': {'EntityCommonStockSharesOutstanding': {'units': {'shares': [
                {'end': '2016-12-01', 'filed': '2016-12-15', 'accn': 'old', 'val': 100},
                {'end': '2017-01-12', 'filed': '2017-01-12', 'accn': 'future', 'val': 200},
            ]}}}}}
            Path(tmp, '0000000001.json').write_text(json.dumps(data))
            result = module.audit(parsed_revision=parsed, revision_metadata=metadata, facts_dir=tmp, decision_at='2017-01-13T13:00:00Z', sample_size=2)
            self.assertEqual(result['sample'][0]['shares_fact']['val'], 100)
            self.assertEqual(result['sample'][1]['status'], 'company_facts_unavailable')
            self.assertFalse(result['backtest_ready'])
            self.assertNotIn('known_at', result['sample'][0]['shares_fact'])

    def test_stale_shares_are_not_accepted_as_current_capitalization(self):
        parsed, metadata = fixture()
        with tempfile.TemporaryDirectory() as tmp:
            data = {'cik': 1, 'facts': {'dei': {'EntityCommonStockSharesOutstanding': {'units': {'shares': [
                {'end': '2010-03-19', 'filed': '2010-03-26', 'accn': 'stale', 'val': 100},
            ]}}}}}
            Path(tmp, '0000000001.json').write_text(json.dumps(data))
            result = module.audit(parsed_revision=parsed, revision_metadata=metadata, facts_dir=tmp, decision_at='2017-01-13T13:00:00Z', sample_size=2)
            self.assertEqual(result['sample'][0]['status'], 'as_filed_shares_unavailable')
            self.assertIsNone(result['sample'][0]['shares_fact'])

    def test_conflicting_same_day_facts_are_not_resolved_by_guessing(self):
        parsed, metadata = fixture()
        with tempfile.TemporaryDirectory() as tmp:
            data = {'cik': 1, 'facts': {'dei': {'EntityCommonStockSharesOutstanding': {'units': {'shares': [
                {'end': '2016-12-01', 'filed': '2016-12-15', 'accn': 'a', 'val': 100},
                {'end': '2016-12-01', 'filed': '2016-12-15', 'accn': 'b', 'val': 200},
            ]}}}}}
            Path(tmp, '0000000001.json').write_text(json.dumps(data))
            result = module.audit(parsed_revision=parsed, revision_metadata=metadata, facts_dir=tmp, decision_at='2017-01-13T13:00:00Z', sample_size=2)
            self.assertEqual(result['sample'][0]['status'], 'ambiguous_same_day_share_values')
            self.assertIsNone(result['sample'][0]['shares_fact'])

    def test_sec_acceptance_is_matched_by_accession_and_not_assumed_publication(self):
        parsed, metadata = fixture()
        with tempfile.TemporaryDirectory() as tmp:
            facts = {'cik': 1, 'facts': {'dei': {'EntityCommonStockSharesOutstanding': {'units': {'shares': [
                {'end': '2016-12-01', 'filed': '2016-12-15', 'accn': 'old', 'val': 100},
            ]}}}}}
            Path(tmp, '0000000001.json').write_text(json.dumps(facts))
            indexes = {'cik': '1', 'filings': {'recent': {'accessionNumber': ['old'], 'filingDate': ['2016-12-15'],
                       'acceptanceDateTime': ['2016-12-15T21:00:00.000Z']}, 'files': []}}
            Path(tmp, 'CIK0000000001.json').write_text(json.dumps(indexes))
            result = module.audit(parsed_revision=parsed, revision_metadata=metadata, facts_dir=tmp, submissions_dir=tmp,
                                  decision_at='2017-01-13T13:00:00Z', sample_size=2)
            self.assertEqual(result['sample'][0]['acceptance_status'], 'accepted_before_decision')
            self.assertEqual(result['sample'][0]['acceptance_at'], '2016-12-15T21:00:00.000Z')
            self.assertIn('not proof', result['note'])
            self.assertFalse(result['backtest_ready'])
            indexes['filings']['recent']['accessionNumber'] = ['different']
            Path(tmp, 'CIK0000000001.json').write_text(json.dumps(indexes))
            result = module.audit(parsed_revision=parsed, revision_metadata=metadata, facts_dir=tmp, submissions_dir=tmp,
                                  decision_at='2017-01-13T13:00:00Z', sample_size=2)
            self.assertEqual(result['sample'][0]['acceptance_status'], 'accession_not_found')

    def test_revision_after_decision_or_mismatched_metadata_is_rejected(self):
        parsed, metadata = fixture()
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaisesRegex(ValueError, 'not available before'):
                module.audit(parsed_revision=parsed, revision_metadata=metadata, facts_dir=tmp, decision_at='2017-01-09T19:50:51Z', sample_size=2)
            metadata['query']['pages']['42']['revisions'][0]['revid'] = 100
            with self.assertRaisesRegex(ValueError, 'does not match'):
                module.audit(parsed_revision=parsed, revision_metadata=metadata, facts_dir=tmp, decision_at='2017-01-13T13:00:00Z', sample_size=2)


if __name__ == '__main__':
    unittest.main()
