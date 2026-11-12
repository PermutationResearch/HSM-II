// The SVG source offered by a bar card (2026-11-12) must be standalone, escaped and derived from the same rows.
import test from 'node:test';
import assert from 'node:assert/strict';
import { barSvg } from '../core/json-runtime/research-visual-tools.mjs';

test('a bar card source is a standalone escaped SVG with labels, ticks and values', () => {
  const svg = barSvg({ kind: 'bar', title: 'Stars <top 15>', unit: 'k', rows: [{ label: 'OpenBB', value: 75.3 }, { label: '<script>', value: 16.9 }, { label: 'Rotki', value: 4.1 }] });
  assert.match(svg, /^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg"/);
  assert.match(svg, /viewBox="0 0 960 \d+"/);
  assert.match(svg, /aria-label="Stars &lt;top 15&gt;"/);
  assert.match(svg, /&lt;script&gt;/, 'labels are escaped');
  assert.ok(!svg.includes('<script>'), 'no raw markup from a label');
  assert.match(svg, />75\.3 k</);
  assert.match(svg, />0</, 'axis starts at zero');
  assert.equal((svg.match(/<rect /g) || []).length, 3, 'one bar per row');
  assert.ok(svg.indexOf('OpenBB') < svg.indexOf('Rotki'), 'rows keep their order');
});
