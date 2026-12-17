import test from 'node:test';import assert from 'node:assert/strict';
import {compactTable,parseCompactTable} from '../core/json-runtime/compact-table.mjs';
test('compact tables preserve column values and reject heterogeneous rows',()=>{const rows=[{name:'A|B\nC',price:1.2,n:null,active:true},{name:'é',price:-2,n:null,active:false}];assert.deepEqual(parseCompactTable(compactTable(rows)),rows);assert.equal(compactTable([{a:1},{b:2}]),null);assert.equal(compactTable([{a:{x:2}}]),null)});
