import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,mkdirSync,writeFileSync,rmSync,readFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {DatabaseSync} from 'node:sqlite';
import {recordEngineeringWriteback,parseWritebackArguments} from '../memory/writeback-cli.mjs';
const digest=bytes=>createHash('sha256').update(bytes).digest('hex');

test('engineering write-back resolves actual committed blobs and records proposals without adopting them',t=>{
 const root=mkdtempSync(join(tmpdir(),'writeback-repo-')),repo=join(root,'repo'),home=join(root,'home'),review=join(root,'review');mkdirSync(repo);mkdirSync(review);t.after(()=>rmSync(root,{recursive:true,force:true}));
 const env={...process.env};for(const key of Object.keys(env))if(key.startsWith('GIT_'))delete env[key];
 const git=args=>execFileSync('git',['-C',repo,...args],{env,encoding:'utf8',stdio:['ignore','pipe','pipe']}).trim();
 git(['init','-q']);git(['config','user.name','Fixture']);git(['config','user.email','fixture@example.invalid']);
 writeFileSync(join(repo,'README.md'),'Fixture repository\n');git(['add','README.md']);git(['commit','-qm','Fixture baseline']);const base=git(['rev-parse','HEAD']);
 const path='web/research/adr/0001-test.md';mkdirSync(join(repo,'web/research/adr'),{recursive:true});writeFileSync(join(repo,path),'# Test decision\n\nStatus: proposed\n');git(['add',path]);git(['commit','-qm','Propose fixture decision']);const head=git(['rev-parse','HEAD']);
 writeFileSync(join(review,'case-draft.mjs'),'export const CASE = {author:"draft"};\n');
 const receipt=recordEngineeringWriteback(['--repo',repo,'--home',home,'--session','fixture-checkpoint','--commit','HEAD','--base',base,'--adr',path,'--review-root',review,'--case-draft','case-draft.mjs']);
 assert.equal(receipt.unresolved.length,0);assert.equal(receipt.outputs.length,3);assert.equal(receipt.outputs.find(o=>o.kind==='adr_proposal').commit,head);assert.equal(receipt.outputs.find(o=>o.kind==='adr_proposal').sha256,digest(readFileSync(join(repo,path))));assert.ok(receipt.outputs.filter(o=>o.kind!=='code_commit').every(o=>o.review_state==='proposed'));
 const db=new DatabaseSync(join(home,'sessions.sqlite'),{readOnly:true});try{assert.equal(JSON.parse(db.prepare('SELECT body FROM session_writebacks WHERE id=?').get(receipt.id).body).id,receipt.id);assert.equal(db.prepare('SELECT count(*) n FROM inbox').get().n,0,'engineering checkpoints do not create runnable research messages');}finally{db.close();}
 const protectedDraft=recordEngineeringWriteback(['--repo',repo,'--home',home,'--session','bad-case','--review-root',root,'--case-draft',join(repo,'web/research/eval/product-cases.mjs')]);assert.equal(protectedDraft.outputs.length,0);assert.match(protectedDraft.unresolved[0].error,/Canonical eval/);
 assert.throws(()=>parseWritebackArguments(['--adopt','yes']),/owner-only/);
});
