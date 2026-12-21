"""Authorized bounded core builds only. Does not create/start/connect databases."""
from pathlib import Path
import subprocess,os,time,signal,json,hashlib,datetime
BASE=Path(__file__).resolve().parent
RECORD=json.loads((BASE/'proof/private-implementation.json').read_text())
CHECKOUT=Path(RECORD['candidate'])
TARGET=Path('/Volumes/HSMAuditBuildCache/hsm-console-chat-fix-1013/target')
TEMPS=Path('/Volumes/HSMAuditBuildCache/session-integration-20261013-01a134ae/compiler-tmp')
OUT=BASE/'proof/core-build-unique-device'
OUT.mkdir(mode=0o700,exist_ok=True)
INPUTS=json.loads((CHECKOUT/'.git/legacy-profile-evidence/compile-inputs.json').read_text())
assert INPUTS['source_tree']==RECORD['source_tree']
START=time.monotonic();
anchor=json.loads((BASE/'proof/core-build-device-attempt-anchor.json').read_text()) if (BASE/'proof/core-build-device-attempt-anchor.json').exists() else None
elapsed=(datetime.datetime.now(datetime.timezone.utc)-datetime.datetime.fromisoformat(anchor['started_at'])).total_seconds() if anchor else 0
DEADLINE=START+max(0,600-elapsed)

def now():return datetime.datetime.now(datetime.timezone.utc).isoformat()
def tree():return subprocess.check_output(['git','-C',str(CHECKOUT),'write-tree'],text=True).strip()
def verify_source():
 assert tree()==RECORD['source_tree']
 assert all(hashlib.sha256((CHECKOUT/path).read_bytes()).hexdigest()==pin for path,pin in RECORD['source_sha256'].items())

def stop_owned(process):
 if process.poll() is None:
  assert os.getpgid(process.pid)==process.pid
  os.killpg(process.pid,signal.SIGTERM)
  try:process.wait(timeout=20)
  except subprocess.TimeoutExpired:
   os.killpg(process.pid,signal.SIGKILL);process.wait(timeout=10)

build_env={key:os.environ[key] for key in ['PATH','HOME','USER','LOGNAME','LANG','LC_ALL'] if key in os.environ}
build_env.update({'TMPDIR':str(TEMPS),'HSM_CARGO_TARGET_DIR':str(TARGET),'CARGO_BUILD_JOBS':'1','HSM_CARGO_TEST_JOBS':'1','CARGO_INCREMENTAL':'0','CARGO_PROFILE_DEV_DEBUG':'0','CARGO_PROFILE_TEST_DEBUG':'0','RUSTUP_TOOLCHAIN':'1.97.0','RUSTUP_AUTO_INSTALL':'0','RUSTC_WRAPPER':'','CARGO_BUILD_RUSTC_WRAPPER':'','HSM_COMPANY_OS_IGNORE_ENV_FILES':'1','SQLX_OFFLINE':'true','HSM_CARGO_MIN_FREE_KIB':'2621440','HSM_VERIFIED_MIGRATION_MANIFEST':INPUTS['canonical_manifest'],'HSM_VERIFIED_LEGACY493_MANIFEST':INPUTS['legacy_manifest']})
state={'schema':'hsm.legacy493.core_compile.v1','source_tree':RECORD['source_tree'],'started_at':now(),'budget_seconds':600,'target':str(TARGET),'tmpdir':str(TEMPS),'shared_deadline_at':(datetime.datetime.fromisoformat(anchor['started_at'])+datetime.timedelta(seconds=600)).isoformat() if anchor else (datetime.datetime.now(datetime.timezone.utc)+datetime.timedelta(seconds=600)).isoformat(),'original_started_at':anchor['started_at'] if anchor else now(),'total_budget_seconds_across_attempts':600,'status':'running','stages':[],'database_connected':False,'production_binary_built':False}
def save(): (OUT/'state.json').write_text(json.dumps(state,indent=2)+'\n')
verify_source();save()
commands=[('rehearsal',['bash','scripts/cargo-reliable.sh','test','--locked','--offline','-p','company-os-core','--test','legacy493_profile_rehearsal','--no-run','--message-format=json']),('lib',['bash','scripts/cargo-reliable.sh','test','--locked','--offline','-p','company-os-core','--lib','--no-run','--message-format=json'])]
try:
 for name,command in commands:
  verify_source()
  assert time.monotonic()<DEADLINE,'shared core compiler budget exhausted'
  stage={'name':name,'command':command,'start':now(),'status':'running'};state['stages'].append(stage)
  with (OUT/f'{name}.stdout.jsonl').open('w') as stdout,(OUT/f'{name}.stderr.log').open('w') as stderr:
   process=subprocess.Popen(command,cwd=CHECKOUT,env=build_env,stdout=stdout,stderr=stderr,start_new_session=True)
   stage['pid']=process.pid;stage['pgid']=os.getpgid(process.pid);save();print(json.dumps({'stage':name,'pid':process.pid,'pgid':stage['pgid'],'start':stage['start']}),flush=True)
   try:
    while process.poll() is None:
     if time.monotonic()>DEADLINE:
      stage['stopped_reason']='ten minute shared core budget';stop_owned(process);break
     for location in [Path('/private/tmp'),TARGET]:
      info=os.statvfs(location)
      if info.f_bavail*info.f_frsize<2621440*1024:
       stage['stopped_reason']='raised2.5GiB floor';stop_owned(process);break
     time.sleep(2)
   finally:stop_owned(process)
   stage['exit_code']=process.returncode;stage['end']=now();stage['status']='passed' if process.returncode==0 else 'failed';save()
  if process.returncode!=0:raise RuntimeError(f'{name} compile failed ({process.returncode}); inspect exact stderr')
  verify_source()
  artifacts=[]
  for line in (OUT/f'{name}.stdout.jsonl').read_text().splitlines():
   try:entry=json.loads(line)
   except json.JSONDecodeError:continue
   if entry.get('reason')=='compiler-artifact' and entry.get('executable'):
    artifact=Path(entry['executable']);artifacts.append({'target':entry['target']['name'],'executable':str(artifact),'executable_sha256':hashlib.sha256(artifact.read_bytes()).hexdigest(),'bytes':artifact.stat().st_size,'mtime_ns':artifact.stat().st_mtime_ns})
  wanted='legacy493_profile_rehearsal' if name=='rehearsal' else 'company_os_core'
  match=[x for x in artifacts if x['target']==wanted];assert len(match)==1,('missing actual executable',wanted,artifacts)
  receipt={'schema':'hsm.legacy493.actual_core_build.v1','exit_code':0,'test_target':wanted,'source_tree':RECORD['source_tree'],**match[0],'command':command,'started_at':stage['start'],'completed_at':stage['end'],'actual_cargo_stdout':str(OUT/f'{name}.stdout.jsonl'),'actual_cargo_stderr':str(OUT/f'{name}.stderr.log'),'private_fixture_compile_inputs':str(CHECKOUT/'.git/legacy-profile-evidence/compile-inputs.json'),'database_connected':False}
  (OUT/f'{name}-build-receipt.json').write_text(json.dumps(receipt,indent=2)+'\n');stage['receipt']=str(OUT/f'{name}-build-receipt.json');save()
 lib=json.loads((OUT/'lib-build-receipt.json').read_text())
 pure=['migration_history::tests::legacy_upgrade_accepts_only_exact_baseline_and_ordered_execution_prefix','migration_history::tests::every_baseline_checksum_is_checked_and_dirty_unknown_duplicate_rows_refuse','migration_history::tests::selected_profile_cannot_relabel_the_other_history','migration_history::tests::legacy_approved_494_accepts_only_pinned_ui_and_ordered_remaining_prefix']
 state['pure_tests']=[]
 for name in pure:
  result=subprocess.run([lib['executable'],'--exact',name,'--nocapture','--test-threads=1'],cwd=CHECKOUT,env=build_env,capture_output=True,text=True,timeout=30)
  log=OUT/(name.rsplit('::',1)[1]+'.log');log.write_text(result.stdout+result.stderr)
  passed=result.returncode==0 and '1 passed; 0 failed' in result.stdout
  state['pure_tests'].append({'name':name,'exit_code':result.returncode,'status':'passed' if passed else 'failed','log':str(log)});save();assert passed,name
 verify_source();state['status']='core_builds_and_four_pure_tests_passed';state['completed_at']=now();save();print(json.dumps({'status':state['status'],'state':str(OUT/'state.json')}),flush=True)
except BaseException as error:
 state['status']='failed';state['failure']=str(error);state['completed_at']=now();save();print(json.dumps({'status':'failed','reason':str(error),'state':str(OUT/'state.json')}),flush=True);raise
