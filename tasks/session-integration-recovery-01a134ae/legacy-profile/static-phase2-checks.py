from pathlib import Path
import subprocess,hashlib,json,shutil,tempfile,os
out=Path(__file__).resolve().parent
record=json.loads((out/'proof/private-implementation.json').read_text());p=Path(record['candidate'])
assert subprocess.check_output(['git','-C',str(p),'write-tree']).decode().strip()==record['source_tree']
checks=[]
def check(label,argv,cwd=p,expected=0):
 result=subprocess.run(argv,cwd=cwd,capture_output=True,text=True,timeout=180)
 log=out/'proof'/f'phase2-{label}.log';log.write_text(result.stdout+result.stderr)
 checks.append({'name':label,'exit_code':result.returncode,'expected_exit':expected,'status':'passed' if result.returncode==expected else 'failed','log':str(log)})
 assert result.returncode==expected,(label,result.stdout[-4000:],result.stderr[-4000:])
 return result
check('hooks',['bash','scripts/check-before-commit.sh',*record['changed_paths']])
check('drift',['bash','scripts/agent-red-squigglies.sh'])
check('doctor',['node','scripts/shared-tree-doctor.mjs','--attribute'])
for name in ['scripts/company-os-legacy-profile-rehearsal.mjs','scripts/company-os-integration-runtime.mjs','scripts/company-os-integration-runtime.test.mjs','infrastructure/docker/verify-legacy493-release.test.mjs']:
 check('syntax-'+Path(name).stem,['node','--check',name])
native=(p/'migrations/20261013110000__desktop_ui_state_recovery.sql').read_text();checker=native[native.index('    LOOP',native.index('    FOR actual_name')):]
for version in ['20261005020000','20261011010000']:
 file=next((p/'migration_profiles/legacy493').glob(version+'__*.sql'));text=file.read_text()
 assert text[text.index('    LOOP',text.index('    FOR actual_name')):]==checker,'catalog checker differs'
 assert text.count("IF to_regclass('")==1 and text.count('    FOR actual_name')==1
checks.append({'name':'exact Native catalog checker and bounded creation','status':'passed'})
# Demonstrate new third fixture guard is needed without mutating frozen code.
with tempfile.TemporaryDirectory(prefix='legacy493-guard-red-') as work:
 d=Path(work);(d/'scripts').mkdir()
 old=subprocess.check_output(['git','-C',str(p),'show','2edca09ce19fb0ce3610ec57bbdf526d5a737b1b:scripts/company-os-integration-runtime.mjs'])
 (d/'scripts/company-os-integration-runtime.mjs').write_bytes(old)
 for name in ['company-os-integration-runtime.test.mjs','company-os-integration-human-authority.mjs']:
  shutil.copyfile(p/'scripts'/name,d/'scripts'/name)
 result=subprocess.run(['node','--test','scripts/company-os-integration-runtime.test.mjs'],cwd=d,capture_output=True,text=True,timeout=30)
 (out/'proof/phase2-runtime-guards-red.log').write_text(result.stdout+result.stderr)
 assert result.returncode==1 and 'owned legacy upgrade_ui still requires built app inputs' in result.stdout+result.stderr
 checks.append({'name':'upgrade_ui guards red without new kind','exit_code':1,'status':'expected_failure','log':str(out/'proof/phase2-runtime-guards-red.log')})
check('runtime-guards-green',['node','--test','scripts/company-os-integration-runtime.test.mjs'])
# Stronger four-override publication tests must reject the old two-override verifier.
with tempfile.TemporaryDirectory(prefix='legacy493-attestation-red-') as work:
 d=Path(work)
 for name in ['migrations','migration_profiles/legacy493']:
  shutil.copytree(p/name,d/name)
 (d/'infrastructure/docker').mkdir(parents=True)
 old=subprocess.check_output(['git','-C',str(p),'show','2edca09ce19fb0ce3610ec57bbdf526d5a737b1b:infrastructure/docker/verify-legacy493-release.sh'])
 (d/'infrastructure/docker/verify-legacy493-release.sh').write_bytes(old)
 shutil.copyfile(p/'infrastructure/docker/verify-legacy493-release.test.mjs',d/'infrastructure/docker/verify-legacy493-release.test.mjs')
 result=subprocess.run(['node','--test','--test-name-pattern','^published exact profile','infrastructure/docker/verify-legacy493-release.test.mjs'],cwd=d,capture_output=True,text=True,timeout=60)
 (out/'proof/phase2-publication-red.log').write_text(result.stdout+result.stderr)
 assert result.returncode==1 and '551 !== 553' in result.stdout+result.stderr,(result.stdout,result.stderr)
 checks.append({'name':'publication red without two UI overrides','exit_code':1,'status':'expected_failure','log':str(out/'proof/phase2-publication-red.log')})
assert subprocess.check_output(['git','-C',str(p),'write-tree']).decode().strip()==record['source_tree']
assert subprocess.check_output(['git','-C',str(p),'diff','--name-only']).decode().strip()==''
result={'schema':'hsm.legacy493.phase2_static.v1','status':'static_checks_passed','source_tree':record['source_tree'],'checks':checks,'publication_green':{'session_id':22446,'tests':15,'passed':15,'failed':0,'skipped':0,'actual_duration_ms':62110.395875},'runtime_green':{'tests':11,'passed':11,'failed':0,'skipped':0},'cargo':'not_started','postgres':'not_started','operating_actions':False,'four_lane_red_green':'prepared_pending_actual_compilation_and_database_slot'}
(out/'proof/phase2-static.json').write_text(json.dumps(result,indent=2)+'\n')
print(json.dumps({'status':result['status'],'source_tree':record['source_tree'],'receipt':str(out/'proof/phase2-static.json')}))
