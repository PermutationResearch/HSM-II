from pathlib import Path
import hashlib, subprocess, json, os, signal, time, shutil
root=Path('/Users/cno/hyper-stigmergic-morphogenesisII/external/company-os-desktop')
d=Path('/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/checkpoint-01a13466')
src=root/'crates/ui/src/composer.rs';binary=Path('/private/tmp/zeron-repair-01a13466-app/debug/deps/zeron_ui-b43c52bb48cc5ea4')
env=dict(os.environ,RUSTUP_TOOLCHAIN='1.97.0',RUSTUP_AUTO_INSTALL='0',CARGO_TARGET_DIR='/private/tmp/zeron-repair-01a13466-app',CARGO_PROFILE_DEV_DEBUG='0',CARGO_PROFILE_TEST_DEBUG='0',CARGO_INCREMENTAL='0',CARGO_BUILD_JOBS='1',RUSTC_WRAPPER='',RUSTC_WORKSPACE_WRAPPER='')
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def run(args,name):
 log=d/(name+'.log');start=time.monotonic();disk=[]
 with log.open('w') as f:
  p=subprocess.Popen(args,cwd=root,env=env,stdout=f,stderr=subprocess.STDOUT,start_new_session=True)
  while p.poll() is None:
   free=shutil.disk_usage('/private/tmp').free;disk.append({'seconds':round(time.monotonic()-start,1),'free_bytes':free})
   if free<500*1024*1024:
    os.killpg(p.pid,signal.SIGTERM);p.wait(timeout=30);raise RuntimeError('owned build stopped at500MiB floor')
   if time.monotonic()-start>240:
    os.killpg(p.pid,signal.SIGTERM);p.wait(timeout=30);raise RuntimeError('owned check exceeded240sec')
   time.sleep(1)
 receipt={'args':args,'exit':p.returncode,'seconds':time.monotonic()-start,'log':str(log),'disk':disk,'source_sha256':sha(src)}
 if binary.exists():receipt.update(binary=str(binary),binary_sha256=sha(binary),binary_bytes=binary.stat().st_size)
 (d/(name+'-receipt.json')).write_text(json.dumps(receipt,indent=2)+'\n');print(name,p.returncode,round(receipt['seconds'],2),flush=True)
 if 'build' not in name or p.returncode:print(log.read_text()[-3500:],flush=True)
 return p.returncode
build=['cargo','test','--offline','-p','zeron-ui','--lib','--no-run']
tests=['narrow_docked_composer_preserves_the_minimum_input_width','conversation_resize_reflows_the_live_draft_and_preserves_the_flip','dock_morph_restores_skinny_height_with_a_continuous_editor_origin','dock_reflow_keeps_text_growth_and_model_controls_continuous']
for t in tests:
 assert run([str(binary),'composer::tests::'+t,'--exact','--nocapture','--test-threads=1'],'ui-composer-settled-green-'+t)==0
before=src.read_text();before_sha=sha(src)
fixed='''            // Attachment and voice both precede the model in the expanded row.
            - 2.0 * (28.0 + ACTION_UTILITY_GAP)'''
original='''            - 28.0
            - ACTION_UTILITY_GAP'''
assert before.count(fixed)==1
(d/'composer-proof-current-source.rs').write_text(before)
(d/'composer-proof-source.json').write_text(json.dumps({'before_sha256':before_sha,'fixed':fixed,'original':original},indent=2)+'\n')
src.write_text(before.replace(fixed,original))
try:
 assert run(build,'ui-composer-geometry-red-build')==0
finally:
 now=src.read_text();assert now.count(original)==1,'refuse ambiguous restoration';src.write_text(now.replace(original,fixed));assert sha(src)==before_sha,'concurrent edit detected, geometry restored but complete hash changed'
print('exact source restored',before_sha,flush=True)
assert run([str(binary),'composer::tests::dock_reflow_keeps_text_growth_and_model_controls_continuous','--exact','--nocapture','--test-threads=1'],'ui-composer-geometry-red')==101
assert run(build,'ui-composer-restored-green-build')==0
for t in tests:
 assert run([str(binary),'composer::tests::'+t,'--exact','--nocapture','--test-threads=1'],'ui-composer-restored-green-'+t)==0
assert run([str(binary),'--nocapture','--test-threads=1'],'ui-full-library-current-green')==0
print('ALL CURRENT GREEN / GEOMETRY RED / EXACT RESTORE GREEN / FULL LIBRARY PASSED',flush=True)
