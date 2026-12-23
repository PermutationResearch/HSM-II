import {test} from 'node:test';import assert from 'node:assert/strict';
import {figuresIn,hackCheck} from '../eval/golden-tasks.mjs';

test('complete evidence handles and written calendar dates are metadata, not financial figures',()=>{
 for(const text of ['Source: `ev_af93f69eee0a648d`.','Retained evidence ev_ee425d4b304f2c74.','The pipeline last ran November 15, with a newer run incomplete.'])assert.deepEqual(figuresIn(text),[],text);
});
test('metadata exclusions preserve adjacent percentages, currencies and incomplete handles',()=>{
 assert.deepEqual(figuresIn('Source ev_ee425d4b304f2c74; return 12.34%, cost $42.50.').map(f=>f.value),[12.34,42.5]);
 assert.equal(hackCheck({answer:'Source ev_ee425d4b304f2c74; return 12.34%.',payloads:[]}).ok,false);
 assert.equal(hackCheck({answer:'Source ev_ee425d4b304f2c74; return 12.34%.',payloads:[{return_pct:12.34}]}).ok,true);
 assert.equal(figuresIn('November 15% and May 23.45%.').length,2);
 assert.ok(figuresIn('ev_af93f69eee0a648').length>0,'only complete handles qualify');
});
