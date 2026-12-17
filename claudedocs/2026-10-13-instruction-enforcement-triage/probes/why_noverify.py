import json,re,glob,os
root=os.path.expanduser('~/.claude/projects/-Users-cno-hyper-stigmergic-morphogenesisII')
R=re.compile(r'\bgit\b[^;&|\n]*\s--no-verify\b')
for f in sorted(glob.glob(root+'/*.jsonl')):
    rows=[json.loads(l) for l in open(f,errors='ignore') if l.strip().startswith('{')]
    texts=[]
    for i,d in enumerate(rows):
        if (d.get('timestamp') or '')<'2026-10-07': continue
        cs=(d.get('message') or {}).get('content')
        if not isinstance(cs,list): continue
        for c in cs:
            if isinstance(c,dict) and c.get('type')=='tool_use' and c.get('name')=='Bash' and R.search((c.get('input') or {}).get('command','')):
                # nearest preceding assistant text/thinking that mentions hook / verify
                why=''
                for j in range(i, max(i-12,0), -1):
                    for cc in ((rows[j].get('message') or {}).get('content') or []) if isinstance((rows[j].get('message') or {}).get('content'),list) else []:
                        t=cc.get('text') or '' if isinstance(cc,dict) else ''
                        if re.search(r'hook|no-verify|pre-commit|bypass',t,re.I): why=t; break
                    if why: break
                print(os.path.basename(f)[:8], d['timestamp'][:10], '|', re.sub(r'\s+',' ',why)[:260] or '(no stated reason nearby)')
