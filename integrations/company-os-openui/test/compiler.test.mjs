import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { compileVisual, validateCompiled } from '../compiler.mjs';
import { validateFormValues } from '../form-values.mjs';

test('compiler produces bounded data and stable keys', async () => {
  const doc = await compileVisual('root = Stack([Text("hello")]);');
  const updated = await compileVisual('root = Stack([Text("updated")]);');
  assert.equal(doc.root.props.children[0].key, updated.root.props.children[0].key, 'editing text preserves component identity');
  assert.equal(validateCompiled(JSON.parse(JSON.stringify(doc))).root.typeName, 'Stack');
  assert.throws(() => validateCompiled({...doc,version:'unknown'}));
  assert.throws(() => validateCompiled({...doc,root:{...doc.root,props:{children:[],onclick:'evil'}}}));
});
test('binding values come only from trusted resolver', async () => {
  const source = 'root = Stack([GroundedRecord("account")]);';
  await assert.rejects(compileVisual(source));
  const doc = await compileVisual(source, {resolveBinding: async id => ({title:id,fields:[{label:'Balance',value:'12'}]})});
  assert.equal(doc.bindings.account.fields[0].value, '12');
  assert.equal(doc.root.props.children[0].props.bindingId, 'account');
});
test('grounded binding resolution is single-flight and bounded', async () => {
  const repeated = (count) => Array.from({length: count}, () => 'GroundedRecord("account")').join(',');
  let calls = 0;
  const doc = await compileVisual(`root = Stack([Row([${repeated(80)}]), Row([${repeated(20)}])])`, {
    resolveBinding: async id => { calls += 1; await new Promise(resolve => setTimeout(resolve, 1)); return {title:id, fields:[]}; },
  });
  assert.equal(calls, 1, 'duplicate grounded records share one backend read');
  assert.equal(doc.bindings.account.title, 'account');
  const unique = Array.from({length: 33}, (_, index) => `GroundedRecord("a${index}")`).join(',');
  await assert.rejects(compileVisual(`root = Stack([${unique}])`, {resolveBinding: async id => ({title:id, fields:[]})}), /too many grounded records/);
});
test('form values enforce required, range and option admission', () => {
  const fields = [{name:'count',label:'Count',type:'number',min:1,max:5,required:true},{name:'choice',label:'Choice',type:'select',options:['a','b']}];
  assert.deepEqual(validateFormValues(fields,{count:3,choice:'a'}), {count:3,choice:'a'});
  assert.throws(() => validateFormValues(fields,{count:8,choice:'a'}));
  assert.throws(() => validateFormValues(fields,{count:3,choice:'forged'}));
  assert.throws(() => validateFormValues(fields,{count:3,choice:'a',extra:'x'}));
});
test('form descriptors compile and malformed fields are rejected', async () => {
  const doc=await compileVisual('root = Stack([Form("contact", "Contact", [{name:"email",label:"Email",type:"text",required:true}], "Review")]);');
  assert.equal(doc.root.props.children[0].props.fields[0].type,'text');
  await assert.rejects(compileVisual('root = Stack([Form("contact", "Contact", [{name:"choice",label:"Choice",type:"select"}], "Review")]);'));
  assert.throws(()=>validateFormValues(doc.root.props.children[0].props,{email:'x'.repeat(4097)}));
  assert.deepEqual(validateFormValues(doc.root.props.children[0].props,{}, {partial:true}),{});
});

test('server compiler runs under React Server Component resolution', () => {
  const compiler = new URL('../compiler.mjs', import.meta.url).href;
  const script = `import { compileVisual } from ${JSON.stringify(compiler)};
    const document = await compileVisual('root = Stack([Text("server compiled")]);');
    if (document.root.props.children[0].props.text !== 'server compiled') throw new Error('wrong compiled value');`;
  const result = spawnSync(process.execPath, ['--conditions=react-server', '--input-type=module', '--eval', script], { encoding: 'utf8' });
  assert.equal(result.status, 0, result.stderr);
});

test('documents compiled by the v2 library still validate; unknown versions do not', async () => {
  const doc = await compileVisual('root = Stack([Text("stored")]);');
  assert.equal(doc.version, 'company-os-openui.v3');
  assert.doesNotThrow(() => validateCompiled({ ...doc, version: 'company-os-openui.v2' }), 'a stored v2 Surface must keep rendering');
  assert.throws(() => validateCompiled({ ...doc, version: 'company-os-openui.v9' }), /Unsupported visual library version/);
});
