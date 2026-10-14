from pathlib import Path
import json,os,subprocess,sys
base=Path('/tmp/zeron-fix-build/debug')
fp=base/'.fingerprint'; deps=base/'deps'; out=Path('/tmp/zeron-desktop-agent-harness')
def selected(parent,name):
 d=json.loads((fp/parent/('lib-'+parent.rsplit('-',1)[0].replace('-','_')+'.json')).read_text())
 wanted=next(x[3] for x in d['deps'] if x[1]==name)
 check=wanted.to_bytes(8,'little').hex()
 for f in fp.glob('*/lib-'+name):
  if f.read_text().strip()==check:return f.parent.name
 raise Exception((parent,name,check))
axum='axum-4536b6dcb9fb3c9e'; sqlx='sqlx-aa5913639d81d593'; sqlxpg=selected(sqlx,'sqlx_postgres')
crates={'axum':axum,'sqlx':sqlx,'serde_json':selected(axum,'serde_json'),'uuid':selected(sqlxpg,'uuid'),'chrono':selected(sqlxpg,'chrono'),'tokio':selected(axum,'tokio'),'tower':'tower-b10daabe711328e9','ed25519_dalek':'ed25519-dalek-877228175c54b593','base64':'base64-8b04a89f29915460','sha2':'sha2-2c16571bd77711a5','rand':'rand-7cf1f0f05e946bd8','tracing':'tracing-70dbfafc99a74845'}
mode=sys.argv[1]
args=['rustc','--test','--edition=2021','-C','debuginfo=0','-L','dependency='+str(deps),str(out/(mode+'.rs')),'-o',str(out/(mode+'-tests'))]
for name,artifact in crates.items():args+=['--extern',name+'='+str(deps/('lib'+name+'-'+artifact.rsplit('-',1)[1]+'.rlib'))]
for d in (base/'build').glob('*/out'):args+=['-L','native='+str(d)]
env=os.environ.copy();env.update({'RUSTUP_TOOLCHAIN':'1.97.0','CARGO_MANIFEST_DIR':str(out),'CARGO_PKG_NAME':'zeron-desktop-agent-harness','CARGO_PKG_VERSION':'0.0.0'})
(out/'artifact-manifest.json').write_text(json.dumps(crates,indent=2)+'\n')
print('Compiling exact endpoint harness:',mode,flush=True)
r=subprocess.run(args,env=env,cwd=out)
sys.exit(r.returncode)
