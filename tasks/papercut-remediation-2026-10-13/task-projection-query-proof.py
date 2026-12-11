import argparse,json,re,sqlite3,pathlib,sys
parser=argparse.ArgumentParser(description='Isolated task endpoint SQL projection simulation; no Rust or PostgreSQL execution.')
parser.add_argument('output',type=pathlib.Path)
parser.add_argument('--source',type=pathlib.Path,default=pathlib.Path('src/company_os/http_tasks.rs'))
parser.add_argument('--queries-dir',type=pathlib.Path,help='Directory containing papercut-task-projection-get-before.sql and papercut-task-projection-list-before.sql')
args=parser.parse_args()
queries={}
if args.queries_dir:
 for label in ['get','list']:
  queries[label]=(args.queries_dir/f'papercut-task-projection-{label}-before.sql').read_text()
else:
 source=args.source.read_text()
 for label,marker in [('get','let snapshot = sqlx::query_as::<_, TaskRunSnapRow>('),('list','let snaps = sqlx::query_as::<_, TaskRunSnapRow>(')]:
  fragment=source[source.index(marker):]
  queries[label]=re.search(r'r#"([\s\S]*?)"#',fragment).group(1)
# Only PostgreSQL's array ANY is translated; SELECT/CASE/JOIN/filter text is production source.
queries={k:v.replace('=ANY($2)',' IN ($2)').replace('=ANY($3)',' IN (:terminal0,:terminal1,:terminal2,:terminal3)') for k,v in queries.items()}
base={'snapshot_status':'running','canonical_status':'error','canonical_company':'a','canonical_task':'t','canonical_run':'r','snapshot_run':'r','canonical_finished':'2026-10-13T01:00:00Z','snapshot_finished':None,'state':'in_progress','terminal_run':None}
cases=[
 ('terminal error',{},'error','2026-10-13T01:00:00Z'),
 ('terminal success',{'canonical_status':'success'},'success','2026-10-13T01:00:00Z'),
 ('terminal handoff',{'canonical_status':'waiting'},'waiting','2026-10-13T01:00:00Z'),
 ('cancelled maps to task error',{'canonical_status':'cancelled'},'error','2026-10-13T01:00:00Z'),
 ('deferred is live even with corrupt finished stamp',{'canonical_status':'deferred'},'running',None),
 ('settlement pending preserved',{'snapshot_status':'settlement_pending','canonical_status':'success'},'settlement_pending',None),
 ('existing terminal snapshot preserved',{'snapshot_status':'error','canonical_status':'success','snapshot_finished':'2026-10-12T01:00:00Z'},'error','2026-10-12T01:00:00Z'),
 ('cross company refused',{'canonical_company':'b'},'running',None),
 ('cross task refused',{'canonical_task':'other'},'running',None),
 ('other exact run refused',{'canonical_run':'other'},'running',None),
 ('unbound run preserved',{'snapshot_run':None},'running',None),
 ('missing canonical run preserved',{'canonical_run':None},'running',None),
 ('old terminal task without terminal id visible',{'state':'done'},'error','2026-10-13T01:00:00Z'),
]
results=[]
for label,sql in queries.items():
 for name,overrides,expected_status,expected_finished in cases:
  fixture=base|overrides
  with sqlite3.connect(':memory:') as db:
   db.row_factory=sqlite3.Row
   db.executescript('''CREATE TABLE task_run_snapshots(task_id TEXT,company_id TEXT,run_id TEXT,dispatch_generation TEXT,run_status TEXT,tool_calls INTEGER,log_tail TEXT,finished_at TEXT,updated_at TEXT); CREATE TABLE tasks(id TEXT,company_id TEXT,state TEXT,terminal_run_id TEXT); CREATE TABLE agent_runs(id TEXT,company_id TEXT,task_id TEXT,status TEXT,finished_at TEXT);''')
   db.execute('INSERT INTO tasks VALUES(?,?,?,?)',('t','a',fixture['state'],fixture['terminal_run']))
   db.execute('INSERT INTO task_run_snapshots VALUES(?,?,?,?,?,?,?,?,?)',('t','a',fixture['snapshot_run'],'generation',fixture['snapshot_status'],0,'snapshot log',fixture['snapshot_finished'],'2026-10-12T00:00:00Z'))
   if fixture['canonical_run'] is not None:db.execute('INSERT INTO agent_runs VALUES(?,?,?,?,?)',(fixture['canonical_run'],fixture['canonical_company'],fixture['canonical_task'],fixture['canonical_status'],fixture['canonical_finished']))
   params={'1':'a','2':'t','3':'unused','4':'cancelled','5':'error','6':'running',**{f'terminal{i}':status for i,status in enumerate(['waiting','success','error','cancelled'])}}
   row=db.execute(sql,params).fetchone()
   passed=row is not None and row['run_status']==expected_status and row['finished_at']==expected_finished and row['dispatch_generation']=='generation' and row['log_tail']=='snapshot log'
   results.append({'endpoint':label,'case':name,'pass':passed,'expected_status':expected_status,'actual_status':row['run_status'] if row else None,'expected_finished':expected_finished,'actual_finished':row['finished_at'] if row else None})
# Preserve the existing list endpoint's terminal_run_id visibility filter.
with sqlite3.connect(':memory:') as db:
 db.executescript('''CREATE TABLE task_run_snapshots(task_id TEXT,company_id TEXT,run_id TEXT,dispatch_generation TEXT,run_status TEXT,tool_calls INTEGER,log_tail TEXT,finished_at TEXT,updated_at TEXT); CREATE TABLE tasks(id TEXT,company_id TEXT,state TEXT,terminal_run_id TEXT); CREATE TABLE agent_runs(id TEXT,company_id TEXT,task_id TEXT,status TEXT,finished_at TEXT); INSERT INTO tasks VALUES('t','a','done','different'); INSERT INTO task_run_snapshots VALUES('t','a','r','generation','running',0,'',NULL,'old'); INSERT INTO agent_runs VALUES('r','a','t','error','new');''')
 row=db.execute(queries['list'],{'1':'a','2':'t','3':'unused','4':'cancelled','5':'error','6':'running',**{f'terminal{i}':status for i,status in enumerate(['waiting','success','error','cancelled'])}}).fetchone()
 results.append({'endpoint':'list','case':'terminal_run_id mismatch remains hidden','pass':row is None})
report={'coverage':'SQLite execution of actual task endpoint SELECT SQL with PostgreSQL ANY array syntax translated; not Rust/SQLx/PostgreSQL/HTTP coverage','cases':results,'passed':sum(r['pass'] for r in results),'failed':sum(not r['pass'] for r in results)}
args.output.write_text(json.dumps(report,indent=2)+'\n')
print(json.dumps({k:v for k,v in report.items() if k!='cases'}));sys.exit(bool(report['failed']))
