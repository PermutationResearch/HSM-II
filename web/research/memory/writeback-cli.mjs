#!/usr/bin/env node
// Record engineering output after it exists. This CLI has no adoption or critic-writing operation.
import {resolve,join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {homedir} from 'node:os';
import {createEvidenceStore} from '../core/evidence-store.mjs';
import {createSessionJournal} from './session-journal.mjs';
import {createArtifactResolver,resolveWritebackCommit} from './writeback-artifacts.mjs';

export function parseWritebackArguments(args){
 const allowed=new Set(['--repo','--repo-id','--home','--session','--commit','--base','--adr','--tad','--case-draft','--adr-draft','--review-root','--evidence','--reason']);
 const options=new Map();for(let i=0;i<args.length;i++){const key=args[i],value=args[++i];if(!allowed.has(key)||!value||value.startsWith('--'))throw Error('Use a known flag and its value; adoption is owner-only');const list=options.get(key)??[];list.push(value);options.set(key,list);}
 return {one:key=>options.get(key)?.at(-1),many:key=>options.get(key)??[]};
}
export function recordEngineeringWriteback(args){
 const options=parseWritebackArguments(args),repo=resolve(options.one('--repo')??process.cwd()),repoId=options.one('--repo-id')??'hsm-ii',sessionId=options.one('--session');
 if(!sessionId)throw Error('--session is required');
 const home=resolve(options.one('--home')??process.env.RESEARCH_HOME??process.env.MARKET_DESK_HOME??join(homedir(),'.market-desk'));
 const revision=options.one('--commit'),commit=resolveWritebackCommit(repo,revision??'HEAD'),proposals=[];
 if(revision)proposals.push({kind:'code_commit',commit,base:options.one('--base')});
 for(const [flag,kind] of [['--adr','adr_proposal'],['--tad','tad_proposal']])for(const path of options.many(flag))proposals.push({kind,path,commit});
 for(const [flag,kind] of [['--adr-draft','adr_proposal'],['--case-draft','case_draft']])for(const path of options.many(flag))proposals.push({kind,scope:'review',path});
 const reason=options.one('--reason');if(!proposals.length&&!options.many('--evidence').length&&!reason)throw Error('Name an output or supply --reason');
 const evidence=createEvidenceStore({home}),store=createSessionJournal({home,evidence,resolveProposal:createArtifactResolver({repo,repoId,reviewRoot:options.one('--review-root')})});
 try{return store.recordEngineeringWriteback({session:{id:sessionId,thread_id:null,kind:'engineering_checkpoint',identity:{repo_id:repoId,repo_commit:commit,baseline:options.one('--base')??null}},status:'checkpointed',stopReason:'engineering_checkpoint',proposals,referenceIds:options.many('--evidence'),noOutputReason:reason?{code:'no_new_artifact',detail:reason}:null});}finally{store.close();evidence.close();}
}
if(process.argv[1]&&resolve(process.argv[1])===fileURLToPath(import.meta.url)){
 try{const [command,...args]=process.argv.slice(2);if(command!=='record')throw Error('Usage: writeback-cli.mjs record --session <id> [--commit HEAD --base <sha>] [--adr <repo-path>] [--reason <text>]');const receipt=recordEngineeringWriteback(args);process.stdout.write(JSON.stringify(receipt,null,2)+'\n');if(receipt.unresolved.length)process.exitCode=1;}
 catch(error){process.stderr.write(String(error.message)+'\n');process.exitCode=1;}
}
