import assert from 'node:assert/strict';
import {waitForRpcBudget} from '../rpc-budget.mjs';
const controller=new AbortController();
const pending=waitForRpcBudget(200,controller.signal);
controller.abort();
await assert.rejects(pending,/shutdown/,'shutdown must cancel queued RPC work instead of waiting for its budget slot');
await assert.rejects(waitForRpcBudget(0,controller.signal),/shutdown/,'already cancelled work must not start');
await waitForRpcBudget(1,new AbortController().signal);
console.log('rpc budget: queued and subsequent work cancel on shutdown');
