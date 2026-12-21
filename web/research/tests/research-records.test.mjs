import test from 'node:test';
import assert from 'node:assert/strict';
import { projectRecords } from '../ui/research-records.mjs';

test('nested saved studies expose bounded real recordsets, including serialized saved configuration', () => {
  const result = projectRecords({ name: 'Study', spec: JSON.stringify({ result: { alternatives: [{ name: 'A', rows: [{ time: 1700000000, return_pct: 0 }, { time: 1700000100, return_pct: -2 }] }] } }) }, { maxRows: 1 });
  const rows = result.tables.find(table => table.path === 'spec.result.alternatives[].rows');
  assert.equal(rows.rows[0].return_pct, 0);
  assert.equal(rows.coverage.total_rows, 2); assert.equal(rows.coverage.omitted_rows, 1);
  assert.equal(rows.columns.find(column => column.key === 'time').type, 'timestamp');
  assert.equal(result.fields.some(field => field.id === 'spec'), false);
});

test('unknown tuples retain neutral named columns and do not create a mixed scalar recordset', () => {
  const result = projectRecords({ bids: [[100, 2], [99, 3]] });
  assert.equal(result.tables.length, 1);
  assert.deepEqual(result.tables[0].columns.map(column => column.label), ['Column 1', 'Column 2']);
  assert.deepEqual(result.tables[0].rows[0], { 0: 100, 1: 2 });
});

test('business fields lead, internal metadata stays out, dates are typed without treating durations as epochs', () => {
  const result = projectRecords({ kind: 'saved', evidence_id: 'ev_test', tool: 'internal', source: 'Source', observed_at: 1700000000,
    id: 'abc', title: 'Real research', enabled: false, duration_ms: 1700000000000, created_at: 1700000000, date: '2026-11-29', zero: 0 });
  assert.equal(result.fields[0].id, 'title');
  assert.equal(result.fields.some(field => ['kind', 'tool', 'source', 'observed_at', 'evidence_id'].includes(field.id)), false);
  assert.equal(result.fields.find(field => field.id === 'enabled').value, false);
  assert.equal(result.fields.find(field => field.id === 'zero').value, 0);
  assert.equal(result.fields.find(field => field.id === 'created_at').type, 'timestamp');
  assert.equal(result.fields.find(field => field.id === 'duration_ms').type, 'number');
  assert.equal(result.fields.find(field => field.id === 'date').type, 'date');
});

test('document section excerpts disclose all clipped text and preserve safe document links', () => {
  const result = projectRecords({ kind: 'document', title: 'Report', url: '/attachments/report.pdf', sections: [{ title: 'Findings', text: 'A'.repeat(1800) }] });
  assert.equal(result.document.coverage.total_chars, 1800); assert.equal(result.document.coverage.shown_chars, 1200);
  assert.equal(result.document.url, '/attachments/report.pdf');
  assert.equal(projectRecords({ kind: 'document', url: 'javascript:alert(1)' }).document.url, undefined);
});

test('watch sample observation times are dates rather than raw epoch numbers', () => {
  const result = projectRecords({ kind: 'watch_status', samples: [{ at: 1795046100, value: 0.01 }] });
  assert.equal(result.tables[0].columns.find(column => column.key === 'at').type, 'timestamp');
  assert.equal(result.tables[0].rows[0].at, 1795046100, 'formatting must preserve the original observation time');
});

test('empty data and source errors remain honest structured states', () => {
  assert.equal(projectRecords({ rows: [] }).coverage.mode, 'empty');
  const result = projectRecords({ error: 'Provider unavailable', rows: [] });
  assert.equal(result.status.state, 'error'); assert.equal(result.status.detail, 'Provider unavailable');
  assert.equal(result.tables[0].coverage.total_rows, 0);
});


test('empty primary datasets are explicit even beside identity metadata or optional flags', () => {
  assert.equal(projectRecords({ kind: 'price_series', symbol: 'EMPTY', rows: [] }).coverage.empty_records, true);
  assert.equal(projectRecords({ rows: [], flags: ['thin'] }).coverage.empty_records, true);
  assert.equal(projectRecords([]).coverage.empty_records, true);
  assert.equal(projectRecords({ name: 'Metadata', flags: [] }).coverage.empty_records, false);
  assert.equal(projectRecords({ rows: [], observations: [{ value: 0 }] }).coverage.empty_records, false);
  assert.equal(projectRecords({ result: { reports: [] }, name: 'Calendar' }).coverage.empty_records, true);
});
