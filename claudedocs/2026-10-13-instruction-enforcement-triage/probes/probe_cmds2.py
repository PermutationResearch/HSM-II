import json, re, glob, os, collections
root = os.path.expanduser('~/.claude/projects/-Users-cno-hyper-stigmergic-morphogenesisII')
HEREDOC = re.compile(r"<<-?\s*(['\"]?)(\w+)\1.*?\n.*?^\s*\2\s*$", re.S|re.M)
QUOTED = re.compile(r"'[^'\n]*'|\"(?:[^\"\\\n]|\\.)*\"")
def clean(cmd):
    cmd = HEREDOC.sub('<<HEREDOC', cmd)
    return QUOTED.sub("''", cmd)
pats = {
 'no_verify': (r'\bgit\b[^;&|\n]*\s--no-verify\b', '2026-10-07'),
 'git_add_all':   (r'\bgit\s+add\s+(?:-A\b|--all\b|\.(?=\s|$|;|&)|-u\b|--update\b)', '2026-09-05'),
 'raw_br_mutate': (r'(?:^|[;&|(]\s*|&&\s*)br\s+(?:create|update|close|reopen|dep\s+(?:add|remove)|delete|edit|label|comment)\b', '2026-08-02'),
 'whole_rustfmt': (r'(?:^|[;&|]\s*)(?:rustfmt\s+(?![^;&|\n]*--check)[^;&|\n]*\.rs|cargo\s+fmt(?![^;&|\n]*--check))', '2026-09-16'),
 'bare_precommit':(r'(?:^|[;&|]\s*)pre-commit\s+run\b(?![^;&|\n]*--files)', None),
}
cre = {k:(re.compile(v,re.M),d) for k,(v,d) in pats.items()}
by = {k: collections.Counter() for k in pats}; sess={k:collections.defaultdict(set) for k in pats}; ex={}
for f in glob.glob(root+'/*.jsonl'):
    sid=os.path.basename(f)[:8]
    with open(f, errors='ignore') as fh:
        for line in fh:
            if '"Bash"' not in line: continue
            try: d=json.loads(line)
            except Exception: continue
            ts=(d.get('timestamp') or '')[:10]
            c_=(d.get('message') or {}).get('content')
            if not isinstance(c_,list): continue
            for c in c_:
                if isinstance(c,dict) and c.get('type')=='tool_use' and c.get('name')=='Bash':
                    cmd=clean((c.get('input') or {}).get('command',''))
                    for k,(r,rd) in cre.items():
                        m=r.search(cmd)
                        if m:
                            phase = 'nodate' if not rd else ('after' if ts>=rd else 'before')
                            by[k][phase]+=1; sess[k][phase].add(sid)
                            ex.setdefault(k, m.group(0)[:100])
for k,(r,rd) in cre.items():
    print(f"{k:14} rule_added={rd or 'unknown':10} " + '  '.join(f"{p}: {by[k][p]} calls/{len(sess[k][p])} sessions" for p in sorted(by[k])) + f"   match e.g. {ex.get(k,'')!r}")
