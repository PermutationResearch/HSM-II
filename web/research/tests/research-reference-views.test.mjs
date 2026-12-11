import 'node:test'; // Declares the runner these top-level asserts run under, for scripts/ci-suite-inventory.mjs.
import assert from 'node:assert/strict';
import {comparisonSpecStream} from '../core/json-runtime/comparison-specstream.mjs';
import test from 'node:test';

test('keeps provenance and review evidence in streamed reference views', () => {
const score={train:{samples:3,mean:0.1},holdout:{samples:2,eligible:4,mean:0.2,positive_count:1},baseline:{holdout:{mean:0}}};
const data={id:'saved-id',created_at:1700000000,question:'Test',product:'trenches',request:{features:[{id:'spread'}],source:{symbol:'BTC'}},result:{schema:'research-comparison/v1',check:{provenance:{sha256:'source-digest',source_schema:'dataset/v1'},outcome:{unit:'percentage_points'}},alternatives:[{name:'spread > 0',score}]}};
const final=[...comparisonSpecStream(data)].at(-1),root=final.elements.root;
assert.equal(root.props.id,'saved-id','saved record identity survives streaming');assert.equal(root.props.check.provenance.sha256,'source-digest','snapshot digest survives streaming');assert.equal(root.props.check.outcome.unit,'percentage_points','outcome units survive streaming');assert.equal(root.props.result_schema,'research-comparison/v1','calculation schema survives streaming');
assert.equal(root.props.request.features[0].id,'spread','stream preserves the feature definition');
assert.equal(root.props.request.source.symbol,'BTC','stream preserves source identity');
assert.equal(final.elements[root.children[0]].props.score.train.samples,3,'stream preserves training evidence');
assert.equal(final.elements[root.children[0]].props.score.holdout.positive_count,1,'stream preserves observed outcome counts');
console.log('research reference views: streamed provenance and review evidence passed');
});
