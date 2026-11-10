import json,re,glob,os,collections
exec(open(os.path.join(os.path.dirname(__file__),'probe_cmds2.py')).read().split('cre = ')[0])  # reuse clean() + pats
MAIN='/Users/cno/hyper-stigmergic-morphogenesisII'
CD=re.compile(r'(?:^|[;&|]\s*)cd\s+(\S+)|\bgit\s+-C\s+(\S+)')
root=os.path.expanduser('~/.claude/projects/-Users-cno-hyper-stigmergic-morphogenesisII')
want={'no_verify':'2026-10-07','git_add_all':'2026-09-05'}
res={k:collections.Counter() for k in want}
for f in glob.glob(root+'/*.jsonl'):
    with open(f,errors='ignore') as fh:
        for line in fh:
            if '"Bash"' not in line: continue
            try: d=json.loads(line)
            except Exception: continue
            ts=(d.get('timestamp') or '')[:10]; cwd=d.get('cwd') or ''
            cs=(d.get('message') or {}).get('content')
            if not isinstance(cs,list): continue
            for c in cs:
                if not(isinstance(c,dict) and c.get('type')=='tool_use' and c.get('name')=='Bash'): continue
                cmd=clean((c.get('input') or {}).get('command',''))  # noqa: F821 (defined by the exec above)
                for k,rd in want.items():
                    if ts<rd or not re.search(pats[k][0],cmd,re.M): continue  # noqa: F821
                    m=CD.search(cmd); tgt=(m.group(1) or m.group(2)) if m else cwd
                    tgt=tgt.strip("'\"")
                    where='main checkout' if tgt.rstrip('/') in (MAIN,'.','') or (not m and cwd==MAIN) else ('worktree/other' )
                    res[k][where]+=1
for k,v in res.items(): print(k, dict(v))
