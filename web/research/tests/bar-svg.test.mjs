// The SVG source offered by a bar card (2026-11-12) must be standalone, escaped and derived from the same rows.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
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

test('SVG bars start at zero and extend in the correct direction', () => {
  for (const values of [[-3, 4], [-3, -1], [1, 4], [0, 0]]) {
    const svg = barSvg({rows: values.map((value, i) => ({label: String(i), value}))});
    const zero = Number(/<line[^>]*data-zero="true"[^>]*x1="([^"]+)"/.exec(svg)?.[1]);
    assert.ok(Number.isFinite(zero), `zero baseline: ${values}`);
    const bars = [...svg.matchAll(/<rect x="([^"]+)"[^>]*width="([^"]+)"/g)].map(m => ({left:Number(m[1]), width:Number(m[2])}));
    values.forEach((value,i) => { const {left,width}=bars[i]; if(value<0) assert.ok(left<zero && Math.abs(left+width-zero)<1e-8, `${value} extends left`); if(value>0) assert.ok(Math.abs(left-zero)<1e-8 && width>0, `${value} extends right`); if(value===0) assert.equal(width,0); });
  }
});

test('percentage fields display a percent symbol in exported labels', () => {
  const svg=barSvg({unit:'expected_return_pct',rows:[{label:'A',value:22.05},{label:'B',value:-0.18}]});
  assert.match(svg,/>22\.05%<\/text>/);assert.match(svg,/>-0\.18%<\/text>/);assert.doesNotMatch(svg,/expected_return_pct/);
});

test('a saved bar chart renders percent units instead of internal field names', async () => {
  const require=createRequire(new URL('../core/json-runtime/research-visual-tools.mjs',import.meta.url));
  const React=require('react');
  const {renderToStaticMarkup}=require('react-dom/server');
  const {VisualCardWithTools}=await import('../core/json-runtime/research-visual-tools.mjs');
  const html=renderToStaticMarkup(React.createElement(VisualCardWithTools,{props:{kind:'bar',title:'Returns',unit:'expected_return_pct',rows:[{label:'A',value:22.05},{label:'B',value:-.18}]}}));
  assert.match(html,/22\.05%/);assert.match(html,/-0\.18%/);assert.doesNotMatch(html,/expected_return_pct/);
});
