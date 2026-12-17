import difflib,hashlib,json,os,pathlib,subprocess,sys,tempfile
owned=pathlib.Path(__file__).parent
expected='b108ff48856cdc253a8b63774a7cf7fbe08f905b'
rows=[]
with tempfile.TemporaryDirectory(prefix='C9-prelaunch-observable-') as directory:
 root=pathlib.Path(directory)
 for label,name in [('prior','build-driver-before-prelaunch-release-recheck.py'),('current','build-driver.py')]:
  lane=root/label;lane.mkdir(); candidate=lane/'candidate'; candidate.mkdir();(candidate/'target/company-os-commands').mkdir(parents=True); bin_dir=lane/'fake-bin';bin_dir.mkdir()
  debug=candidate/'target/company-os-commands/debug';debug.mkdir()
  for binary in ['hsm_console','company-os-command-runner','company-os-provider-broker-cli','company-os-credentials','company-os-provider-evidence']:(debug/binary).write_text('process-double fixture only')
  release=lane/'release.json';release.write_text(json.dumps({'allowed':True,'tree':expected}))
  git=bin_dir/'git';git.write_text('#!/bin/sh\nif [ "$1" = "write-tree" ]; then echo '+expected+'; fi\nexit 0\n');git.chmod(0o700)
  protection=lane/'protect-rebuild-cache.py';protection.write_text('import json,pathlib,sys\np=pathlib.Path(__file__).parent/"release.json"\nif sys.argv[1]=="--detach":\n v=json.loads(p.read_text());v["allowed"]=False;p.write_text(json.dumps(v))\n')
  stub=lane/'owned-process-double.py';stub.write_text('import pathlib\npathlib.Path(__file__).with_name("launch-observed").write_text("launched")\n')
  raw=(owned/name).read_text();source=raw.replace("Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout')",'Path('+repr(str(candidate))+')').replace("Path('/private/tmp/zeron-candidate-api-acceptance-01a13466/C9-scaffolding')",'Path('+repr(str(lane))+')')
  start=source.index("commands = [['cargo'");end=source.index("if sys.argv[1:] == ['--plan']:",start)
  source=source[:start]+'commands = [['+repr(sys.executable)+', '+repr(str(stub))+']]\n'+source[end:]
  driver=lane/'driver.py';driver.write_text(source)
  # Only filesystem paths and external process/git seams differ; gate code is exact.
  (owned/(label+'-prelaunch-fixture-diff.patch')).write_text(''.join(difflib.unified_diff(raw.splitlines(True),source.splitlines(True),fromfile=name,tofile=label+'-process-double.py')))
  env={'PATH':str(bin_dir)+':'+os.environ['PATH'],'HOME':os.environ['HOME'],'USER':os.environ.get('USER','cno')}
  result=subprocess.run([sys.executable,str(driver),'--cached'],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,timeout=20)
  (owned/(label+'-prelaunch-fixture-output.log')).write_text(result.stdout+result.stderr)
  observed=(lane/'launch-observed').exists();receipt=json.loads((lane/'cached-receipt.json').read_text())
  rows.append({'source':label,'source_sha256':hashlib.sha256(raw.encode()).hexdigest(),'fixture_sha256':hashlib.sha256(source.encode()).hexdigest(),'exit':result.returncode,'process_launched_after_release_revoked':observed,'receipt_status':receipt['status'],'abort':receipt['abort']})
  if label=='prior':assert observed and result.returncode==0,'prior driver must expose late-launch race'
  else:assert not observed and result.returncode==75 and receipt['abort']=='parent release revoked before Cargo launch','current driver must refuse late launch before owned process starts'
output={'status':'passed','regression':'observable late process launch after controlled prelude revocation','red':rows[0],'green':rows[1],'real_Cargo_PG_started':False,'scope':'exact driver with only disposable paths/git/process seams transformed; no production source change'}
(owned/'prelaunch-release-observable-red-green.json').write_text(json.dumps(output,indent=2)+'\n');print(json.dumps(output))
