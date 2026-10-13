import test from 'node:test';
import assert from 'node:assert/strict';
import { NextRequest } from 'next/server';
import { POST } from '../app/api/openui/route.ts';

test('compile route requires operator authentication, refuses foreign origins and returns inert compiled data',async()=>{
  const before=process.env.OPERATOR_SECRET;
  process.env.OPERATOR_SECRET='openui-route-test-only';
  try {
    const body=JSON.stringify({operation:'compile',source:'root = Stack([Text("Local preview")])'});
    const request=(headers={})=>new NextRequest('http://localhost/api/openui',{method:'POST',headers,body});
    assert.equal((await POST(request())).status,401);
    assert.equal((await POST(request({authorization:'Bearer openui-route-test-only',origin:'https://foreign.invalid'}))).status,403);
    const response=await POST(request({authorization:'Bearer openui-route-test-only',origin:'http://localhost'}));
    assert.equal(response.status,200);
    assert.equal(response.headers.get('cache-control'),'no-store');
    const result=await response.json();
    assert.equal(result.document.root.props.children[0].props.text,'Local preview');
    assert.equal(result.document.version,'company-os-openui.v3');
    const malformed=new NextRequest('http://localhost/api/openui',{method:'POST',headers:{authorization:'Bearer openui-route-test-only'},body:'{'});
    assert.equal((await POST(malformed)).status,400);
  } finally { if(before===undefined) delete process.env.OPERATOR_SECRET; else process.env.OPERATOR_SECRET=before; }
});
