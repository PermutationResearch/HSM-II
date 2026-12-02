import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,readFile,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath,pathToFileURL} from 'node:url';
import React from '../ui/node_modules/react/index.js';
import {renderToStaticMarkup} from '../ui/node_modules/react-dom/server.node.js';
import {transform} from '../ui/node_modules/esbuild/lib/main.js';
import {projectRecords} from '../ui/research-records.mjs';

// Transform the actual components without bundling or needing a browser runtime.
const temporary=await mkdtemp(join(tmpdir(),'research-data-view-'));
const ui=new URL('../ui/',import.meta.url);
const components=['research-chart','composer-structured-views','composer-data-view'];
try{
 for(const name of components){
  const source=await readFile(new URL(`${name}.jsx`,ui),'utf8');
  const resolved=source.replace(/from '([^']+)'/g,(_match,specifier)=>{
   const target=specifier==='react'?new URL('node_modules/react/index.js',ui):specifier.endsWith('.jsx')?pathToFileURL(join(temporary,specifier.replace('./','').replace('.jsx','.mjs'))):new URL(specifier,ui);
   return `from '${target.href}'`;
  });
  const result=await transform(resolved,{loader:'jsx',jsx:'transform',sourcefile:fileURLToPath(new URL(`${name}.jsx`,ui))});
  await writeFile(join(temporary,`${name}.mjs`),result.code);
 }
 const {ComposerDataView}=await import(pathToFileURL(join(temporary,'composer-data-view.mjs')));
 const render=visual=>renderToStaticMarkup(React.createElement(ComposerDataView,{visual}));

 test('retained documents open as readable excerpts with partial coverage and a usable source link',()=>{
  const visual=projectRecords({kind:'document',title:'Source report',body:'Retained report text. '.repeat(100),url:'/reports/source.pdf'});
  const html=render(visual);
  assert.match(html,/Document excerpt/);assert.match(html,/Preview is partial/);
  assert.match(html,/href="\/reports\/source.pdf"/);assert.match(html,/Retained report text/);
  assert.doesNotMatch(html,/<svg|research-chart-plot/,'documents do not imply historical measurements');
 });

 test('a root status is rendered once while genuine business facts remain visible',()=>{
  const html=render(projectRecords({kind:'watch',status:'active',samples:0,connected:false}));
  assert.equal((html.match(/>active</g)||[]).length,1);
  assert.match(html,/>Samples</);assert.match(html,/>0</);assert.match(html,/>No</);
  assert.doesNotMatch(html,/<svg/);
 });

 test('record previews provide a bounded readable table with filtering, fields and pagination',()=>{
  const visual=projectRecords({trades:Array.from({length:20},(_,index)=>({symbol:`ASSET${index}`,size:index,confirmed:false,price:10+index}))});
  const html=render(visual);
  assert.match(html,/type="search"/);assert.match(html,/Visible fields/);assert.match(html,/aria-sort="none"/);
  assert.match(html,/1–12 of 20 loaded records/);assert.match(html,/>Previous</);assert.match(html,/>Next</);
  assert.match(html,/ASSET0</);assert.match(html,/ASSET11</);assert.doesNotMatch(html,/ASSET12</);
  assert.match(html,/>No</);assert.doesNotMatch(html,/\[object Object\]|<pre/);
 });
}finally{
 await rm(temporary,{recursive:true,force:true});
}
