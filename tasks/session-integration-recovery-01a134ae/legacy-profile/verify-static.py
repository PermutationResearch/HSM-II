"""Read-only artifact integrity/composition check. No database, Cargo, or Git mutation."""
from pathlib import Path
import hashlib,json
ROOT=Path(__file__).resolve().parent
CANDIDATE=ROOT.parents[2]/'.codex/session-integration-01a134ae/checkout'
PROFILE=ROOT/'proposed/migration_profiles/legacy493'
AMENDMENT=ROOT/'amendment'

def sha(p):return hashlib.sha384(p.read_bytes()).hexdigest()
assert hashlib.sha256((ROOT/'legacy493-proposal.patch').read_bytes()).hexdigest()=='5ebd79cb2b9ea8d12bb1b1ac7b829b3fb0f154323f2776263dc75a7ed73cb648'
pins=json.loads((ROOT/'proof/source-files.json').read_text())
for name,pin in pins.items():
 assert hashlib.sha256((ROOT/'original'/name).read_bytes()).hexdigest()==pin
 assert hashlib.sha256((CANDIDATE/name).read_bytes()).hexdigest()==pin
baseline={}
for p in sorted(PROFILE.glob('baseline-*.tsv')):
 for line in p.read_text().splitlines():
  v,n,h=line.split('\t');assert int(v) not in baseline;baseline[int(v)]=(n,h)
assert len(baseline)==493
normalized=json.dumps([{'checksum':h,'version':str(v)} for v,(_,h) in sorted(baseline.items())],sort_keys=True,separators=(',',':'))+'\n'
assert hashlib.sha384(normalized.encode()).hexdigest()=='25335ce06190a595d85822e286059ec61c997c37c524d860502409aa4de15c4b1572a7ab320b26a8f657b569963ea20f'
assert sha(PROFILE/'canonical-backfills.tsv')=='6b331748d0240225944675e27ee7317b39c627a36f163b5b87541213bdedb768b21c6a2620a5514cd6f622fa9692a242'
backfills={int(v):(n,h) for v,n,h in [line.split('\t') for line in (PROFILE/'canonical-backfills.tsv').read_text().splitlines()]}
assert len(backfills)==48 and not (baseline.keys()&backfills.keys())
canonical={}
for p in (CANDIDATE/'migrations').glob('*.sql'):
 v=int(p.name.split('__')[0]);assert v not in canonical;canonical[v]=(p.name,sha(p))
assert len(canonical)==542
for v,(n,h) in baseline.items():
 p=PROFILE/n if v==20261013010000 else CANDIDATE/'migrations'/n
 assert sha(p)==h
for v,row in backfills.items():assert canonical[v]==row
assert set(canonical)-set(baseline)-set(backfills)=={20261013020300}
assert sha(PROFILE/'20261013020200__company_erasure_outbox.sql')==canonical[20261013010000][1]
registry=json.loads((AMENDMENT/'override-registry.json').read_text())
assert sha(AMENDMENT/'migration_profiles/legacy493/overrides.tsv')==registry['registry_sha384']
assert [int(x['version']) for x in registry['overrides']]==[20261007150000,20261008030000]
legacy=dict(canonical);legacy[20261013010000]=baseline[20261013010000];legacy[20261013020200]=('20261013020200__company_erasure_outbox.sql',canonical[20261013010000][1])
old="coalesce(metadata->>'grant_source','')='human_desktop_agent'\n                            AND coalesce(action_scope,'')='company_os:tasks'"
new="coalesce(metadata->>'grant_source','')='human_desktop_agent'\n                            AND coalesce(action_scope,'') IN ('company_os:tasks','company_os:assignments')"
for row in registry['overrides']:
 v=int(row['version']);assert v not in baseline and canonical[v][1]==row['canonical_sha384']
 original=(CANDIDATE/row['canonical_path']).read_text();copy=(AMENDMENT/row['profile_path']).read_text();assert sha(AMENDMENT/row['profile_path'])==row['profile_sha384'];assert original.count(old)==1
 expected=original.replace(old,new)
 if v==20261008030000:
  scope="           AND delegation.action_scope='company_os:tasks'"
  compatible="""           AND (
               (delegation.metadata->>'grant_source'='human_desktop_agent'
                AND worker.adapter_type='zeron-desktop'
                AND delegation.action_scope IN ('company_os:tasks','company_os:assignments'))
               OR (delegation.metadata->>'grant_source'='human_crm_capture_agent'
                AND worker.adapter_type='crm-email-capture'
                AND delegation.action_scope='company_os:tasks')
           )"""
  start=expected.index('CREATE OR REPLACE FUNCTION public.company_human_desktop_delegation_root_is_live(');end=expected.index('$$;',start)+3;body=expected[start:end];assert body.count(scope)==1;expected=expected[:start]+body.replace(scope,compatible)+expected[end:]
 assert copy==expected,'unexpected change outside reviewed compatibility hunks'
 legacy[v]=(Path(row['profile_path']).name,row['profile_sha384'])
assert all(legacy[v]==row for v,row in baseline.items())
result={'schema':'hsm.legacy493.recovery_static.v1','status':'static_integrity_passed_only','original_patch_sha256':'5ebd79cb2b9ea8d12bb1b1ac7b829b3fb0f154323f2776263dc75a7ed73cb648','original_paths':16,'baseline_rows':493,'canonical_rows':542,'proposed_selected_profile_rows':len(legacy),'pending_profile_rows':len(legacy)-493,'override_versions':[int(x['version']) for x in registry['overrides']],'canonical_inputs_unchanged':True,'all_493_original_filename_and_checksum_pairs_preserved':True,'overrides_known_unapplied':True,'override_changes_exactly_three_reviewed_hunks':True,'compiler_ran':False,'database_connected':False,'runtime_checked':False,'publication_checked':False,'production_or_candidate_patch_applied':False}
print(json.dumps(result,indent=2))
