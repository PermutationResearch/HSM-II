import React from 'react';
import { defineComponent } from '@openuidev/react-lang';
import { z } from 'zod/v4';
import { formSchema, identifier, initialFormValues, validateFormValues } from './form-values.mjs';
const h = React.createElement;
export const VisualContext = React.createContext(null);
function FormComponent({props}) {
  const host = React.useContext(VisualContext);
  const [local,setLocal] = React.useState(() => initialFormValues(props.fields));
  const [error,setError] = React.useState('');
  const prefix = React.useId();
  const values = {...initialFormValues(props.fields),...(host?.state?.[props.id] ?? local)};
  const update = (name,value) => { const next={...values,[name]:value}; setLocal(next); host?.onState?.({...host.state,[props.id]:next}); };
  const submit = () => {
    try { const clean=validateFormValues(props.fields,values); setError(''); host?.onSubmit?.({formId:props.id,values:clean}); }
    catch(cause) { setError(cause.message); }
  };
  // Sandboxed frames intentionally omit allow-forms; native submission is blocked.
  // The trusted handler emits bounded data without permitting form navigation.
  return h('form',{className:'oui-card',onSubmit:event=>event.preventDefault(),onKeyDown:event=>{
    if(event.key==='Enter' && event.target.tagName!=='TEXTAREA' && event.target.tagName!=='BUTTON') { event.preventDefault(); if(host?.onSubmit) submit(); }
  }},h('h3',null,props.title),props.fields.map(field=>{
    const id=`${prefix}-${field.name}`;
    const common={id,name:field.name,required:field.required,value:values[field.name],onChange:event=>update(field.name,field.type==='checkbox'?event.target.checked:field.type==='number'&&event.target.value!==''?Number(event.target.value):event.target.value)};
    const input=field.type==='select'?h('select',common,h('option',{value:''},'Choose'),field.options.map(value=>h('option',{key:value,value},value))):field.type==='textarea'?h('textarea',{...common,maxLength:8000}):h('input',{...common,type:field.type,min:field.min,max:field.max,...(field.type==='checkbox'?{checked:values[field.name],value:undefined}:{maxLength:8000})});
    return h('div',{key:field.name},h('label',{htmlFor:id},field.label),input);
  }),error&&h('p',{role:'alert'},error),h('button',{type:'button',onClick:submit,disabled:!host?.onSubmit},props.submitLabel));
}
export const Form = defineComponent({name:'Form',description:'Local validated form; submitting sends values for governed host review.',props:formSchema,component:FormComponent});
export const bindingSchema = z.object({title:z.string().max(8000),fields:z.array(z.object({label:z.string().max(500),value:z.string().max(8000)}).strict()).max(80)}).strict();
export const GroundedRecord = defineComponent({name:'GroundedRecord',description:'Display a trusted server record by an authorized binding identifier. Never supply record values.',props:z.object({bindingId:z.string().max(100).regex(/^(?:[A-Za-z][A-Za-z0-9_-]{0,63}|(?:task|memory):[0-9a-fA-F-]{36})$/)}).strict(),component:({props})=>{
  const record=React.useContext(VisualContext)?.bindings?.[props.bindingId];
  return record?h('section',{className:'oui-card'},h('h3',null,record.title),record.fields.map((field,i)=>h('dl',{key:i},h('dt',null,field.label),h('dd',null,field.value)))):h('p',{role:'status'},'Record unavailable');
}});
