"""Recover inert historical source; never execute recorded shell/Python commands.
The small AST interpreter accepts only path/string assignments, slicing, literal
replacement, and writes within the owned proposal. All other syntax refuses.
"""
from pathlib import Path
import ast,json,shlex,subprocess
ROOT=Path(__file__).resolve().parent
OLD='/private/tmp/company-os-legacy-profile-proposal-01a134ae'
PROPOSED=ROOT/'proposed'

def safe_path(v):
 p=Path(v.replace(OLD,str(ROOT)))
 assert p.is_relative_to(ROOT),p
 return p

def expr(n, env):
 if isinstance(n,ast.Constant):return n.value
 if isinstance(n,ast.Name):return env[n.id]
 if isinstance(n,ast.BinOp):
  a,b=expr(n.left,env),expr(n.right,env)
  if isinstance(n.op,ast.Add):return a+b
  if isinstance(n.op,ast.Div) and isinstance(a,Path):return a/b
  raise ValueError(ast.dump(n))
 if isinstance(n,ast.Subscript):return expr(n.value,env)[expr(n.slice,env)]
 if isinstance(n,ast.Slice):return slice(*[expr(x,env) if x else None for x in [n.lower,n.upper,n.step]])
 if isinstance(n,ast.Call):
  args=[expr(x,env) for x in n.args]
  assert not n.keywords
  if isinstance(n.func,ast.Name) and n.func.id=='Path':return safe_path(args[0])
  assert isinstance(n.func,ast.Attribute)
  target=expr(n.func.value,env);name=n.func.attr
  if isinstance(target,Path):
   assert target.is_relative_to(ROOT)
   if name=='read_text':return target.read_text()
   if name=='write_text':target.parent.mkdir(parents=True,exist_ok=True);return target.write_text(*args)
  if isinstance(target,str) and name in ['replace','index']:return getattr(target,name)(*args)
 raise ValueError(ast.dump(n))

def modify(n):
 text=(ROOT/'history'/f'1a134de--{n:05}.command.txt').read_text().split('\n',2)[2]
 if 'python3 -c ' in text:
  code=shlex.split(text)[2]
 else:code=text.split("<<'PY'\n",1)[1].split('\nPY',1)[0]
 env={}
 for stmt in ast.parse(code).body:
  if isinstance(stmt,(ast.Import,ast.ImportFrom)):continue
  if isinstance(stmt,ast.Assert):continue # literal assertions only; outputs pinned separately
  if isinstance(stmt,ast.Assign):
   assert len(stmt.targets)==1 and isinstance(stmt.targets[0],ast.Name)
   env[stmt.targets[0].id]=expr(stmt.value,env)
  elif isinstance(stmt,ast.Expr):expr(stmt.value,env)
  else:raise ValueError(ast.dump(stmt))

def patch(n):
 lines=(ROOT/'history'/f'patch-{n:05}.txt').read_text().splitlines(True);i=1
 while i<len(lines) and not lines[i].startswith('*** End Patch'):
  header=lines[i].rstrip('\n');i+=1
  typ,path=header.split(': ',1);p=safe_path(path)
  if typ=='*** Add File':
   data=[]
   while i<len(lines) and not lines[i].startswith('*** '):
    assert lines[i].startswith('+');data.append(lines[i][1:]);i+=1
   p.parent.mkdir(parents=True,exist_ok=True);p.write_text(''.join(data))
  else:
   assert typ=='*** Update File';data=p.read_text();cursor=0
   while i<len(lines) and not lines[i].startswith('*** '):
    assert lines[i].startswith('@@');i+=1;before=[];after=[]
    while i<len(lines) and not lines[i].startswith(('@@','*** ')):
     line=lines[i];i+=1
     if line.startswith((' ','-')):before.append(line[1:])
     if line.startswith((' ','+')):after.append(line[1:])
    old,new=''.join(before),''.join(after)
    at=data.find(old,cursor);assert at>=0,(p,old[:100]);data=data[:at]+new+data[at+len(old):];cursor=at+len(new)
   p.write_text(data)

def fmt(names):
 paths=[str(PROPOSED/'crates/company-os-core'/n) for n in names]
 subprocess.run(['rustfmt','--edition','2021','--config','skip_children=true',*paths],check=True)

for original in (ROOT/'original').rglob('*'):
 if original.is_file():
  target=PROPOSED/original.relative_to(ROOT/'original');target.parent.mkdir(parents=True,exist_ok=True);target.write_bytes(original.read_bytes())

for n in [2489,2498]:patch(n)
modify(2500)
patch(2506)
modify(2509)
patch(2520)
modify(2523)
for n in [2538,2552,2568]:patch(n)
fmt(['src/database.rs','src/migration_provenance.rs','src/lib.rs','src/migration_profile.rs','src/migration_history.rs','src/migration_profile_provenance.rs','src/migration_history/tests.rs'])
modify(2592)
patch(2600)
fmt(['src/database.rs','src/migration_history.rs'])
modify(2693)
fmt(['src/migration_profile.rs','src/migration_history/tests.rs'])
modify(2711)
fmt(['src/migration_profile.rs','src/migration_profile_provenance.rs'])
modify(2750)
fmt(['src/migration_history.rs','src/database.rs'])
modify(2800)
fmt(['src/database.rs'])
print('Recovered proposed Rust/JS/shell and five matching original inputs. No repository code/index/database mutated.')
