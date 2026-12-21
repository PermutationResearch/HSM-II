from pathlib import Path
import json,os,signal,subprocess,time
root=Path('/private/tmp/zeron-synthetic-sole-forward-C9-01a13466')
release=Path('/private/tmp/zeron-candidate-api-acceptance-01a13466/C9-scaffolding/release.json')
tree='b108ff48856cdc253a8b63774a7cf7fbe08f905b'
marker='Root-released owned synthetic sole-forward C9 rehearsal; main cache gate only; no operating state'
prior=json.loads(release.read_text())
assert prior['tree']==tree and prior.get('allowed') is False and prior.get('PG_allowed') is False
(root/'prior-main-release.json').write_text(json.dumps(prior,indent=2)+'\n')
assert not (root/'launch-receipt.json').exists()
def free_kib():return int(subprocess.check_output(['/bin/df','-k','/'],text=True).strip().splitlines()[-1].split()[3])
assert free_kib()>=2.5*1024*1024
scoped={**prior,'allowed':True,'PG_allowed':False,'scope':marker}
release.write_text(json.dumps(scoped,indent=2)+'\n')
child=None
receipt={'schema':'zeron.sole_forward_launch.v1','tree':tree,'status':'launching','supervisorPid':os.getpid(),'resourceFloorGiB':2.5,'operatingStateTouched':False}
def save():
 (root/'launch-receipt.json').write_text(json.dumps(receipt,indent=2)+'\n');(root/'launch-receipt.json').chmod(0o600)
def cancel(sig,frame):
 receipt['cancelled']=True
 if child and child.poll() is None:os.killpg(child.pid,signal.SIGINT)
signal.signal(signal.SIGINT,cancel);signal.signal(signal.SIGTERM,cancel)
try:
 env={**os.environ,'HSM_SYNTHETIC_SOLE_FORWARD_RELEASE':'after-standard-C9-gates'}
 child=subprocess.Popen(['node',str(root/'run.mjs'),'--run'],env=env,start_new_session=True)
 receipt.update(status='running',runnerPid=child.pid,startedAt=time.strftime('%Y-%m-%dT%H:%M:%SZ',time.gmtime()));save();print(json.dumps(receipt),flush=True)
 interrupted=False
 while child.poll() is None:
  if free_kib()<2.5*1024*1024 and not interrupted:
   receipt['resourceFloorCrossed']=True;save();os.killpg(child.pid,signal.SIGINT);interrupted=True
  time.sleep(1)
 code=child.wait();receipt.update(status='passed' if code==0 else 'failed',exitCode=code,finishedAt=time.strftime('%Y-%m-%dT%H:%M:%SZ',time.gmtime()));save()
finally:
 if child and child.poll() is None:os.killpg(child.pid,signal.SIGINT);child.wait()
 current=json.loads(release.read_text())
 if current.get('scope')==marker:release.write_text(json.dumps({**current,'allowed':False,'PG_allowed':False,'scope':'Owned sole-forward rehearsal joined; all further runtime held'},indent=2)+'\n')
 receipt['mainReleaseRestoredHeld']=True;save()
raise SystemExit(receipt.get('exitCode',1))
