import test from 'node:test';
import assert from 'node:assert/strict';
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
