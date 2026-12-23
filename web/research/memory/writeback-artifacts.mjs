import {execFileSync} from 'node:child_process';
import {readFileSync,realpathSync} from 'node:fs';
import {resolve,relative,isAbsolute} from 'node:path';
import {createHash} from 'node:crypto';
import {PROPOSAL_ROOTS} from '../schemas/source-truth.mjs';
const sha=bytes=>createHash('sha256').update(bytes).digest('hex');
const git=(repo,args)=>{const env={...process.env};for(const key of ['GIT_DIR','GIT_WORK_TREE','GIT_INDEX_FILE','GIT_COMMON_DIR','GIT_OBJECT_DIRECTORY','GIT_ALTERNATE_OBJECT_DIRECTORIES'])delete env[key];return execFileSync('git',['-C',repo,...args],{env,encoding:null,stdio:['ignore','pipe','ignore'],maxBuffer:2*1024**2});};
export function resolveWritebackCommit(repo,revision='HEAD'){
 if(revision!=='HEAD'&&!/^[0-9a-f]{40}$/.test(revision))throw Error('Use HEAD or a full commit id');
 const commit=git(repo,['rev-parse','--verify',revision+'^{commit}']).toString().trim();if(!/^[0-9a-f]{40}$/.test(commit))throw Error('Commit is unavailable');return commit;
}
export function createArtifactResolver({repo,repoId='hsm-ii',reviewRoot=null}){
 return reference=>{
  if(reference.kind==='code_commit'){
   const commit=resolveWritebackCommit(repo,reference.commit),base=reference.base?resolveWritebackCommit(repo,reference.base):null;
   if(!base||base===commit)throw Error('A code change needs a distinct session baseline');
   git(repo,['merge-base','--is-ancestor',base,commit]);
   return {kind:'code_commit',authority:'repo',repo_id:repoId,commit,sha256:sha(git(repo,['cat-file','commit',commit])),review_state:'recorded_change'};
  }
  if(!['adr_proposal','case_draft','tad_proposal'].includes(reference.kind))throw Error('Only proposals can be registered by an agent');
  const normalized=String(reference.path??'').replaceAll('\\','/');
  if(normalized.includes('/eval/')||normalized.startsWith('eval/'))throw Error('Canonical eval files cannot be registered as agent drafts');
  if(reference.scope==='review'){
   if(!reviewRoot)throw Error('A review root is required');
   const root=realpathSync(reviewRoot),path=realpathSync(resolve(root,reference.path)),within=relative(root,path);
   if(isAbsolute(within)||within==='..'||within.startsWith('../'))throw Error('Draft is outside the selected review root');
   if(!/\.(?:md|mjs|json)$/.test(path))throw Error('Use a document or structured case draft');
   return {kind:reference.kind,authority:'review_draft',repo_id:repoId,path,commit:null,sha256:sha(readFileSync(path)),review_state:'proposed'};
  }
  const path=reference.path,roots=PROPOSAL_ROOTS;
  if(typeof path!=='string'||isAbsolute(path)||path.split('/').includes('..')||!path.startsWith(roots[reference.kind]))throw Error('Proposal is outside its canonical draft location');
  const commit=resolveWritebackCommit(repo,reference.commit),bytes=git(repo,['show',commit+':'+path]);
  if(reference.kind!=='case_draft'&&!/Status:\s*(?:\*\*)?proposed\b/i.test(bytes.toString()))throw Error('Agent-authored architecture documents must declare proposed status');
  return {kind:reference.kind,authority:'repo',repo_id:repoId,path,commit,sha256:sha(bytes),review_state:'proposed'};
 };
}
