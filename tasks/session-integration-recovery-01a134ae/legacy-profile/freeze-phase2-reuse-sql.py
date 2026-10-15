from pathlib import Path
import subprocess,hashlib,json,shutil,os,datetime
root=Path('/Users/cno/hyper-stigmergic-morphogenesisII')
p=root/'.codex/session-integration-legacy493-01a134ae/checkout'
out=root/'tasks/session-integration-recovery-01a134ae/legacy-profile'
base='87fe357078e4dde637c627cb5c3c8f1c936a1227'
def git(*a):return subprocess.check_output(['git','-C',str(p),*a]).decode().strip()
def sha(f,kind='sha384'):return hashlib.new(kind,f.read_bytes()).hexdigest()
assert git('rev-parse','HEAD')==base
basepaths=git('ls-tree','-r','--name-only',base,'migrations').splitlines()
for name in basepaths:
 assert (p/name).read_bytes()==subprocess.check_output(['git','-C',str(p),'show',f'{base}:{name}']),name
canon=sorted((p/'migrations').glob('*.sql'))
assert len(canon)==544
assert set(x.relative_to(p).as_posix() for x in canon)-set(basepaths)=={'migrations/20261013110000__desktop_ui_state_recovery.sql','migrations/20261013120000__migration_history_attestation.sql'}
assert sha(p/'migrations/20261013110000__desktop_ui_state_recovery.sql')=='8724a29ea57bcc4b01935d8ede30631b3f22634b7053286c6abf3c1cb9a90b21165a4533b222f6185cfce8f38d07994e'
baseline={}
for f in sorted((p/'migration_profiles/legacy493').glob('baseline*.tsv')):
 for line in f.read_text().splitlines():
  version,name,pin=line.split('\t');baseline[version]=(name,pin)
normalized=json.dumps([{'checksum':h,'version':v} for v,(_,h) in sorted(baseline.items())],sort_keys=True,separators=(',',':'))+'\n'
assert len(baseline)==493 and hashlib.sha384(normalized.encode()).hexdigest()=='25335ce06190a595d85822e286059ec61c997c37c524d860502409aa4de15c4b1572a7ab320b26a8f657b569963ea20f'
selected={f.name.split('__')[0]:{'version':f.name.split('__')[0],'name':f.name,'source':f.relative_to(p).as_posix(),'checksum':sha(f)} for f in canon}
selected['20261013010000']={'version':'20261013010000','name':baseline['20261013010000'][0],'source':'migration_profiles/legacy493/'+baseline['20261013010000'][0],'checksum':baseline['20261013010000'][1]}
f=p/'migration_profiles/legacy493/20261013020200__company_erasure_outbox.sql';selected['20261013020200']={'version':'20261013020200','name':f.name,'source':f.relative_to(p).as_posix(),'checksum':sha(f)}
registry=p/'migration_profiles/legacy493/overrides.tsv'
rows=[]
for line in registry.read_text().splitlines():
 version,original,originalpin,copy,copypin=line.split('\t')
 assert version not in baseline and sha(p/original)==originalpin and sha(p/copy)==copypin
 selected[version]={'version':version,'name':Path(copy).name,'source':copy,'checksum':copypin}
 rows.append({'version':version,'original':original,'original_sha384':originalpin,'copy':copy,'copy_sha384':copypin})
assert [r['version'] for r in rows]==['20261005020000','20261007150000','20261008030000','20261011010000']
assert sha(registry) in (p/'crates/company-os-core/src/migration_profile.rs').read_text()
for version,(name,pin) in baseline.items():
 row=selected[version];assert row['name']==name and row['checksum']==pin and sha(p/row['source'])==pin
assert len(selected)==545
# Existing proposal test bodies remain intact; the fourth pure test is appended.
old=subprocess.check_output(['git','-C',str(p),'show','2edca09ce19fb0ce3610ec57bbdf526d5a737b1b:crates/company-os-core/src/migration_history/tests.rs'])
assert (p/'crates/company-os-core/src/migration_history/tests.rs').read_bytes().startswith(old.rstrip()),'existing tests modified'
paths=sorted(set(git('diff','--name-only',base).splitlines()+git('ls-files','--others','--exclude-standard').splitlines()))
assert all(n.startswith(('crates/company-os-core/','docs/company-os/LEGACY493_PROFILE.md','infrastructure/docker/','migration_profiles/legacy493/','migrations/202610131','scripts/company-os-integration-runtime','scripts/company-os-legacy-profile-rehearsal')) for n in paths),paths
subprocess.run(['git','-C',str(p),'add','--',*paths],check=True)
tree=git('write-tree')
assert git('diff','--name-only')==''
patch=subprocess.check_output(['git','-C',str(p),'diff','--cached','--binary',base])
(out/'implementation-profile-phase2.patch').write_bytes(patch)
previous=json.loads((p/'.git/legacy-profile-evidence/compile-inputs.json').read_text())
assert previous['source_tree'] in {'71604f588f86dd6be995d8c33518e9335e4d478e','47b1a31267caee87c818ed285e7a8df3ae9bbe67'}
for label in ['canonical','legacy']:
 manifest_path=Path(previous[label+'_manifest']);assert manifest_path.is_file()
 lines=manifest_path.read_text().splitlines()
 if label=='canonical':
  recorded={line.split('\t')[2]:line.split('\t')[3] for line in lines if line.startswith('migration\t')}
  assert recorded=={f.name:sha(f) for f in canon}
 else:
  recorded={line.split('\t')[1]:line.split('\t')[2] for line in lines if line.startswith('source\t')}
  assert len(recorded)==553 and all(sha(p/name)==pin for name,pin in recorded.items())
inputs={**previous,'source_tree':tree,'status':'owned_fixture_publication_reused_identical_sql_bytes','previous_source_tree':previous['source_tree'],'sql_publication_reused':True,'cargo_started':False,'postgres_started':False}
(p/'.git/legacy-profile-evidence/compile-inputs.json').write_text(json.dumps(inputs,indent=2)+'\n');(out/'proof/private-publication-inputs-phase2.json').write_text(json.dumps(inputs,indent=2)+'\n')
manifest={'schema':'hsm.legacy493.pinned_fixture.v1','status':'pinned_private_rehearsal','profile':'legacy493-v1','source_tree':tree,'canonical_base_commit':base,'baseline':493,'selected':545,'pending':52,'approved_ui_baseline':494,'approved_ui_pending':51,'migrations':list(sorted(selected.values(),key=lambda r:int(r['version'])))}
(p/'.git/legacy-profile-evidence/selected-profile.json').write_text(json.dumps(manifest,indent=2)+'\n')
record={'schema':'hsm.legacy493.private_implementation.v1','status':'phase2_frozen_static_checks_pending','candidate':str(p),'canonical_base_commit':base,'source_tree':tree,'changed_paths':paths,'changed_path_count':len(paths),'patch_sha256':hashlib.sha256(patch).hexdigest(),'migration_counts':{'baseline':493,'approved_ui_baseline':494,'canonical':544,'selected':545,'pending':52,'approved_ui_pending':51,'publication_sources':553},'source_sha256':{n:sha(p/n,'sha256') for n in paths},'all_original_proposal_tests_preserved':True,'canonical_original_migration_bytes_unchanged':True,'four_override_registry_sha384':sha(registry),'overrides':rows,'cargo_started':False,'postgres_started':False,'operating_actions':False,'prepared_compile_driver':str(out/'core-compile-driver.py')}
(out/'proof/private-implementation.json').write_text(json.dumps(record,indent=2)+'\n');(out/'proof/private-implementation-phase2.json').write_text(json.dumps(record,indent=2)+'\n');(out/'proof/phase2-paths.txt').write_text('\n'.join(paths)+'\n')
print(json.dumps({'status':record['status'],'source_tree':tree,'paths':len(paths),'counts':record['migration_counts'],'patch':str(out/'implementation-profile-phase2.patch'),'compile_inputs':str(p/'.git/legacy-profile-evidence/compile-inputs.json')}))
