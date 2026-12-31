"""Project experience. Tool requests cannot perform administrative transitions."""
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import sys
import time
import subprocess
import tempfile
import secrets


def encode(x):
    return json.dumps(x, sort_keys=True, separators=(',', ':'), allow_nan=False)


def key(x):
    return hashlib.sha256(encode(x).encode()).hexdigest()[:24]


def check(ok, message):
    if not ok:
        raise ValueError(message)


def string(x, limit=4096, empty=False):
    check(isinstance(x, str) and (empty or x.strip()) and len(x) <= limit, "invalid or oversized text")
    return x


def transform(steps, text):
    text = string(text, 32768, True)
    for step in steps:
        op = step['op']
        if op == 'replace':
            old = string(step['old'])
            check(text.count(old) == 1, 'expected exactly one anchor')
            text = text.replace(old, string(step['new'], empty=True), 1)
        else:
            check(op in ('require', 'forbid'), 'unsupported operation')
            check((string(step['text']) in text) == (op == 'require'), 'precondition failed')
        check(len(text) <= 32768, 'oversized result')
    return text


def evaluate(candidate, cases, reserved=()):
    seen = set(reserved)
    check(isinstance(cases, list) and 1 <= len(cases) <= 64, 'supply 1 to 64 test cases')
    passed = 0
    for case in cases:
        text = string(case['input'], 32768)
        check(text not in seen, 'duplicate or training input')
        seen.add(text)
        if candidate['steps']:
            expected = string(case['expected'], 32768, True)
            check(expected != text, 'baseline already passes')
            try:
                passed += transform(candidate['steps'], text) == expected
            except ValueError:
                pass
        else:
            # Editorial review only. Never grants execution.
            passed += text in candidate['lesson']
    return {'passed': passed, 'total': len(cases), 'suite': key(cases),
            'mode': 'literal replay' if candidate['steps'] else 'reference text check'}


def project(root):
    here = Path(root).resolve(strict=True)
    for path in (here, *here.parents):
        if (path / '.git').exists():
            return path
    return here


SIGNERS = Path("/Library/Application Support/Blood/experience.allowed_signers")


def private_verdict(candidate, cases):
    """The reviewer keeps these examples. Both changes and abstentions must pass."""
    check(candidate['steps'], 'private evaluation requires executable steps')
    check(isinstance(cases,list) and 2 <= len(cases) <= 64,'supply 2 to 64 private cases')
    reserved = {row['input'] for row in candidate['tests']}
    controls = 0
    for case in cases:
        text = string(case['input'],32768)
        expected = string(case['expected'],32768,True)
        check(text not in reserved,'duplicate or training input')
        reserved.add(text)
        # Failure to match is correct only when this input must stay unchanged.
        try:
            result = transform(candidate['steps'],text)
        except ValueError:
            result = text
        check(result == expected,'independent check failed')
        controls += expected == text
    check(0 < controls < len(cases),'include both changes and preservation controls')
    return dict(passed=len(cases),total=len(cases),controls=controls,
                cases_sha256=hashlib.sha256(encode(cases).encode()).hexdigest())


def complete_private_request(packet, cases):
    check(packet['operation']=='activate' and packet['protocol']=='blood-experience-v1','invalid packet')
    review = packet['review']
    check(review['private'] is True and review['expires']>time.time() and review['nonce'],'invalid challenge')
    check(key(packet['candidate'])==packet['version'],'candidate version mismatch')
    return dict(packet,review=dict(review,**private_verdict(packet['candidate'],cases)))


def replay_packet(packet, cases):
    check(packet['protocol']=='blood-experience-v1' and packet['operation']=='activate', 'unsupported operation')
    c = packet['candidate']
    check(key(c) == packet['version'], 'candidate version mismatch')
    r = packet['review']
    check(r['expires'] > time.time() and r['nonce'], 'expired challenge')
    check(r.get('cases_sha256') == hashlib.sha256(encode(cases).encode()).hexdigest(),
          'review cases differ from challenge')
    actual = (private_verdict(c,cases) if r.get('private') else
              evaluate(c,cases,[row['input'] for row in c['tests']]))
    check(actual['passed']==actual['total'] and all(r[k]==v for k,v in actual.items()), 'independent replay disagrees')
    return dict(verified=True,project=packet['project'],version=packet['version'],verdict=actual)


def verify_signature(packet, proof):
    """Only an administrator-enrolled external reviewer can sign a release."""
    check(SIGNERS.is_file() and not SIGNERS.is_symlink(), "no independent reviewer enrolled")
    for path in (SIGNERS, *SIGNERS.parents):
        info = path.lstat()
        check(not path.is_symlink() and info.st_uid == 0 and not info.st_mode & 0o022,
              "reviewer policy must be administrator-owned and protected")
    verify_packet(SIGNERS, packet, proof)


def verify_packet(policy, packet, proof):
    identity = string(proof.get("reviewer"), 128)
    check(re.fullmatch(r"[A-Za-z0-9_.@+-]+", identity), "invalid signer")
    signature = string(proof.get("signature"), 8192)
    with tempfile.NamedTemporaryFile(mode="w") as f:
        f.write(signature)
        f.flush()
        result = subprocess.run(["/usr/bin/ssh-keygen", "-Y", "verify", "-f", str(policy), "-I", identity,
                                 "-n", "blood-experience-v1", "-s", f.name], input=(encode(packet)+"\n").encode(),
                                capture_output=True, timeout=5)
        check(result.returncode == 0, "independent reviewer signature rejected")


class Journal:
    def __init__(self, config, root, actor):
        path = Path(config) / 'experience'
        path.mkdir(parents=True, exist_ok=True, mode=0o700)
        self.db = sqlite3.connect(path / (key(str(project(root))) + '.sqlite'), timeout=5)
        self.actor = actor
        self.project_key = key(str(project(root)))
        self.verified = set()
        self.db.execute('BEGIN IMMEDIATE')
        self.db.execute('''CREATE TABLE IF NOT EXISTS events(
            seq INTEGER PRIMARY KEY, at INTEGER, kind TEXT, version TEXT, actor TEXT, data TEXT)''')
        self.db.execute('CREATE INDEX IF NOT EXISTS by_version ON events(version, kind, seq)')
        for op in ('UPDATE', 'DELETE'):
            self.db.execute(f"""CREATE TRIGGER IF NOT EXISTS no_{op} BEFORE {op} ON events
                BEGIN SELECT RAISE(ABORT,'append only'); END""")
        self.active = {}
        self.invalid = set()
        self.parents = {}
        for kind, version, data in self.db.execute(
                "SELECT kind,version,data FROM events WHERE kind IN ('activate','rollback','revoke','suspend','disqualify') ORDER BY seq"):
            d = json.loads(data)
            if kind == 'activate':
                self.parents[version] = d['previous']
                self.active[d['name']] = version
            else:
                self.invalid.add(version)
                if kind == 'disqualify':
                    continue
                if d['restore']:
                    self.active[d['name']] = d['restore']
                else:
                    self.active.pop(d['name'], None)

    def record(self, kind, version, data):
        self.db.execute("INSERT INTO events VALUES(NULL,?,?,?,?,?)",
                        (time.time_ns(), kind, version, self.actor, encode(data)))

    def latest(self, kind, version):
        row = self.db.execute("SELECT data FROM events WHERE version=? AND kind=? ORDER BY seq DESC LIMIT 1",
                              (version, kind)).fetchone()
        return json.loads(row[0]) if row else None

    def rights(self):
        default = {'rights':['inspect','propose','use'], 'expires':None}
        grant = self.latest('authority', self.actor) or self.latest('authority', 'default') or default
        if grant['expires'] and grant['expires'] <= time.time():
            return []
        return grant['rights']

    def grant(self, session, rights, minutes):
        check(self.actor == 'local-reviewer', 'human operator required')
        check(session == 'default' or re.fullmatch(r'session-[a-f0-9]{24}', session), 'invalid session')
        check(set(rights) <= {'inspect','propose','use'} and 0 <= minutes <= 43200, 'invalid grant')
        check(not rights or 'inspect' in rights, 'inspection required')
        data = dict(rights=rights,expires=time.time()+minutes*60 if minutes else None)
        self.record('authority', session, data)
        return data

    def candidate(self, version, active=False):
        c = self.latest('proposal', version)
        check(c and key(c) == version, 'unknown or altered version')
        if active:
            check(self.active.get(c['name']) == version, 'inactive version')
            self.trusted(version)
        return c

    def propose(self, d):
        lesson = string(d['lesson'], 8192)
        name = d.get('name') or 'note-' + key(lesson)
        check(re.fullmatch('[a-zA-Z0-9_.-]{1,80}', name), 'invalid name')
        evidence = d.get('evidence', [])
        check(isinstance(evidence, list) and len(evidence) <= 32 and
              all(self.latest('failure', e) for e in evidence), 'unknown failure')
        steps = d.get('steps', [])
        check(isinstance(steps, list) and len(steps) <= 16, 'invalid recipe')
        c = dict(name=name, lesson=lesson, evidence=evidence, steps=steps, tests=d.get('tests', []),
                 previous=self.active.get(name), author=self.actor)
        if steps:
            check(evidence, 'executable proposals require observed failures')
            r = evaluate(c, c['tests'])
            check(r['passed'] == r['total'], 'proposal fails its own tests')
        else:
            check(not c['tests'], 'reference only')
        v = key(c)
        if not self.latest('proposal', v):
            self.record('proposal', v, c)
        return dict(version=v, status=self.status(v))

    def status(self, v):
        if v in self.invalid:
            return 'withdrawn'
        if v in self.active.values():
            try:
                self.trusted(v)
            except (OSError,ValueError,subprocess.SubprocessError):
                return 'quarantined'
            return 'active'
        if v in self.parents:
            return 'superseded'
        return 'pending'

    def private_request(self,v):
        c = self.candidate(v)
        check(self.actor=='local-reviewer' and self.status(v)=='pending' and c['steps'],
              'requires pending executable proposal and operator')
        draft = dict(private=True,nonce=secrets.token_hex(16),expires=int(time.time())+86400,
                     passed=0,total=1)
        self.record('review',v,draft)
        return dict(protocol='blood-experience-v1',operation='activate',project=self.project_key,
                    version=v,candidate=c,review=draft)

    def check_bundle(self,receipt):
        packet = receipt['packet']
        v = packet['version']
        check(self.actor=='local-reviewer' and self.status(v)=='pending','not awaiting approval')
        draft = self.latest('review',v)
        check(draft and draft['expires']>time.time(),'missing or expired review')
        if draft.get('private'):
            review = packet['review']
            n = review['total']
            check(type(n) is int and type(review['controls']) is int and
                  0 < review['controls'] < n <= 64 and review['passed']==n and
                  re.fullmatch('[a-f0-9]{64}',review['cases_sha256']),'invalid private results')
            expected = dict(draft,passed=n,total=n,controls=review['controls'],cases_sha256=review['cases_sha256'])
            check(packet == dict(protocol='blood-experience-v1',operation='activate',
                  project=self.project_key,version=v,candidate=self.candidate(v),review=expected),
                  'review does not match private challenge')
        else:
            check(self.packet(v)==packet,'review does not match current challenge')
        verify_signature(packet,receipt['proof'])
        return v

    def accept_bundle(self,receipt):
        v=self.check_bundle(receipt)
        if receipt['packet']['review'].get('private'):
            self.record('review',v,receipt['packet']['review'])
        return self.activate(v,receipt['proof'])

    def review(self, v, cases):
        c = self.candidate(v)
        check(self.actor != c['author'], 'separate reviewer required')
        check(self.status(v) == 'pending', 'not pending')
        verdict = evaluate(c, cases, [x['input'] for x in c['tests']])
        verdict['cases_sha256'] = hashlib.sha256(encode(cases).encode()).hexdigest()
        verdict['nonce'] = secrets.token_hex(16)
        verdict['expires'] = int(time.time()) + 86400
        self.record('review', v, verdict)
        return verdict

    def packet(self, v):
        c = self.candidate(v)
        review = self.latest('review',v)
        check(review and review.get('nonce') and review['passed'] == review['total'], 'a fresh passing review is required')
        return dict(protocol='blood-experience-v1', operation='activate', project=self.project_key,
                    version=v, candidate=c, review=review)

    def trusted(self, v):
        if v in self.verified:
            return
        entry = self.latest('activate',v)
        check(entry and entry.get('proof'), 'unsigned version quarantined')
        verify_signature(self.packet(v),entry['proof'])
        self.verified.add(v)

    def activate(self, v, proof=None):
        c = self.candidate(v)
        r = self.latest('review', v)
        check(r and r['passed'] == r['total'], 'passing independent review required')
        check(self.status(v) == 'pending' and self.active.get(c['name']) == c['previous'], 'stale proposal')
        check(r.get('cases_sha256'), 'repeat review with the current evaluator')
        check(proof and r.get('expires',0) > time.time(), 'missing independent approval or expired review')
        verify_signature(self.packet(v), proof)
        self.record('activate', v, dict(name=c['name'], previous=c['previous'], review=r, proof=proof))
        self.verified.add(v)
        self.active[c['name']] = v
        self.parents[v] = c['previous']
        return dict(active=v)

    def withdraw(self, v, op, proof=None):
        c = self.candidate(v)
        check(self.active.get(c['name']) == v, 'inactive version')
        restore = self.parents[v] if op != 'revoke' else None
        while restore and restore in self.invalid:
            restore = self.parents[restore]
        self.record(op, v, dict(name=c['name'], restore=restore, proof=proof))
        self.invalid.add(v)
        if restore:
            self.active[c['name']] = restore
        else:
            self.active.pop(c['name'])
        return dict(withdrawn=v, restored=restore)

    def observe(self, log):
        offset = self.latest('cursor', self.actor)
        with open(log, 'rb') as stream:
            if offset and offset['pos'] <= os.fstat(stream.fileno()).st_size:
                stream.seek(offset['pos'])
            start = pos = stream.tell()
            for line in stream:
                if not line.endswith(b'\n'):
                    break
                pos += len(line)
                try:
                    d = json.loads(line)
                except ValueError:
                    continue
                if not isinstance(d, dict):
                    continue
                if 'tool' in d:
                    name = d['tool']
                    if name not in ('read', 'edit', 'write', 'bash', 'apply_patch', 'experience'):
                        name = 'other'
                    failed = bool(d.get('failed'))
                    out = str(d.get('output', '')).lower()
                    why = next((s for s in ('old is not in the file', 'denied', 'not found', 'timeout',
                                             'ambiguous', 'permission') if s in out), 'tool error')
                elif 'check' in d and 'exit' in d:
                    name, failed, why = 'check', d['exit'] != 0, 'nonzero exit'
                elif 'second' in d and 'doubts' in d:
                    name, failed, why = 'review', bool(d['doubts']), 'review incomplete'
                else:
                    continue
                v = key([self.actor, pos, key(line.hex())])
                if failed:
                    detail = dict(tool=name, reason=why)
                    self.record('failure', v, detail)
                    prior = self.db.execute(
                        "SELECT version FROM events WHERE kind='failure' AND data=? ORDER BY seq LIMIT 3",
                        (encode(detail),)).fetchall()
                    if len(prior) == 2:
                        remedy = {
                            'old is not in the file':'Read the current file and use a unique exact anchor before retrying the edit.',
                            'review incomplete':'Leave the change pending until a separate reviewer returns a verdict.',
                            'nonzero exit':'Reproduce the failing check and keep a regression case before changing code.',
                            'denied':'Stop and report the missing permission. Do not retry a denied operation.',
                        }.get(why)
                        if remedy and 'propose' in self.rights():
                            self.propose(dict(name='pattern-'+key(detail),lesson=remedy,
                                              evidence=[x[0] for x in prior]))
                else:
                    self.record('success', v, dict(tool=name))
            if pos != start:
                self.record('cursor', self.actor, dict(pos=pos))
        return {}

    def inventory(self, context=False):
        active = []
        for name, v in sorted(self.active.items()):
            try:
                c = self.candidate(v, True)
            except (OSError, ValueError, subprocess.SubprocessError):
                continue
            active.append(dict(name=name, version=v, lesson=c['lesson'][:500], executable=bool(c['steps'])))
        if context:
            return active[:12]
        failures = [dict(json.loads(data), count=count, evidence=v) for data, count, v, _ in self.db.execute(
            "SELECT data,count(*),version,max(seq) FROM events WHERE kind='failure' GROUP BY data ORDER BY count(*) DESC LIMIT 32")]
        proposals = [dict(version=v, name=json.loads(d)['name'], status=self.status(v)) for v, d in
                     self.db.execute("SELECT version,data FROM events WHERE kind='proposal' ORDER BY seq DESC LIMIT 50")]
        return dict(active=active, proposals=proposals, failures=failures)

    def previews(self, text):
        """No filesystem effects. Surface only exact, unique matches."""
        matches = []
        for active in self.inventory(True):
            if not active['executable']:
                continue
            v = active['version']
            try:
                out = transform(self.candidate(v, True)['steps'], text)
            except ValueError:
                continue
            if out != text:
                matches.append(dict(version=v, proposed=out))
            if len(matches) >= 3:
                break
        return matches

    def match_read(self, request, *, resolve=False):
        """Apply exact, unambiguous approved recipes to a redacted read as data only."""
        if 'use' not in self.rights() or os.environ.get('BLOOD_EXPERIENCE_CONTEXT') == 'off':
            return None
        path = key(string(request['path']))
        text = string(request['text'],48000,True)
        if request['tool'] == 'edit':
            rows = self.db.execute("SELECT version,data FROM events WHERE kind='preview' AND actor=? ORDER BY seq DESC LIMIT 32",
                                   (self.actor,)).fetchall()
            for v, raw in rows:
                item = json.loads(raw)
                if item['path'] == path and item['after'] == key(text.strip()) and v in self.active.values():
                    self.trusted(v)
                    self.record('applied',v,dict(path=path,preview=item['id'],after=item['after']))
                    break
            return None
        check(request['tool']=='read','expected a read')
        if not text or len(text)>32768:
            return None
        matches = self.previews(text)
        if len(matches) != 1:
            return None
        match = matches[0]
        old, new = text.splitlines(), match['proposed'].splitlines()
        if len(old) != len(new) or len(old)>300:
            return None
        changes = [(a,b) for a,b in zip(old,new) if a != b]
        if len(changes) != 1:
            return None
        before, after = changes[0]
        prefix = re.match(r'^\s*\d+(?:#[A-Z0-9]+)?(?:\t|[|:] ?)',before)
        if prefix and after.startswith(prefix[0]):
            before,after = before[prefix.end():], after[prefix.end():]
        if len(before)+len(after)>2048 or not before.strip() or not after.strip():
            return None
        version = match['version']
        if resolve:
            # The model supplies only a path. Recompute against the same read,
            # including unchanged lines and the current active signer policy.
            prior = self.recent('preview',path)
            check(prior and prior[0]==version and prior[1].get('source')==key(text)
                  and prior[1].get('target')==key(match['proposed']), 'read the current reviewed preview first')
            check(text.count(before)==1 and text.replace(before,after,1)==match['proposed'],
                  'repair requires one exact source line')
            check(not re.search(r'(?m)^\[\d+ more lines, from ',text), 'partial read cannot authorize repair')
            ref = secrets.token_hex(10)
            self.record('repair',version,dict(id=ref,preview=prior[1]['id'],path=path,
                                               source=key(text),target=key(match['proposed'])))
            return dict(id=ref, edit=encode(dict(path=request['path'],old=before,new=after)))
        ref = secrets.token_hex(10)
        self.record('preview',version,dict(id=ref,path=path,before=key(before.strip()),after=key(after.strip()),
                                           source=key(text),target=key(match['proposed'])))
        return dict(version=version, original=before, proposed=after)

    def recent(self, kind, path):
        rows = self.db.execute("SELECT version,data FROM events WHERE kind=? AND actor=? ORDER BY seq DESC LIMIT 32",
                               (kind,self.actor))
        for v,raw in rows:
            item = json.loads(raw)
            if item['path']==path:
                return v,item

    def resolve(self, d):
        check('use' in self.rights() and os.environ.get('BLOOD_EXPERIENCE_CONTEXT')!='off',
              'experience use is disabled')
        return self.match_read(dict(d,tool='read'),resolve=True) or dict(status='unchanged')

    def verify(self, d):
        path = key(string(d['path']))
        latest = self.recent('repair',path)
        check(latest and latest[1]['id']==d['id'],'unknown repair attempt')
        v,attempt = latest
        observed = key(string(d['text'],48000,True))
        ok = observed==attempt['target']
        self.record('verified' if ok else 'mismatch',v,dict(path=path,repair=d['id'],observed=observed))
        return dict(status='verified' if ok else 'mismatch',version=v,repair=d['id'])

    def outcome_packet(self, version, attempt):
        """Bind an external verdict to a particular observation, not to a mutable file."""
        self.candidate(version)
        self.trusted(version)
        found = {}
        for seq,at,kind,actor,raw in self.db.execute(
                "SELECT seq,at,kind,actor,data FROM events WHERE version=? AND kind IN ('repair','verified','assessment') ORDER BY seq",
                (version,)):
            row = json.loads(raw)
            if row.get('repair',row.get('id')) != attempt:
                continue
            check(kind != 'assessment', 'attempt already assessed')
            found[kind] = (seq,at,actor,row)
        check('repair' in found and 'verified' in found,'no verified attempt')
        _,_,who,plan = found['repair']
        seq,at,actor,result = found['verified']
        check(actor==who and result['observed']==plan['target'] and result['path']==plan['path'],
              'inconsistent attempt')
        return dict(protocol='blood-experience-v1',operation='assess',project=self.project_key,
                    version=version,repair=attempt,actor=who,seq=seq,at=at,path=plan['path'],
                    before=plan['source'],after=plan['target'])

    def assess(self, receipt):
        check(self.actor=='local-reviewer','external receipt import is operator-only')
        packet = receipt['packet']
        v,attempt = packet['version'],packet['repair']
        expected = self.outcome_packet(v,attempt)
        verdict = packet['verdict']
        check(verdict in ('pass','fail'),'expected pass or fail')
        evidence = string(packet['evidence'],64)
        check(re.fullmatch('[0-9a-f]{64}',evidence),'test evidence must be SHA-256')
        check(packet==dict(expected,verdict=verdict,evidence=evidence),'receipt does not match local repair')
        verify_signature(packet,receipt['proof'])
        self.record('assessment',v,dict(repair=attempt,**receipt))
        if verdict=='fail':
            reason = dict(repair=attempt,evidence=evidence)
            if v in self.active.values():
                return self.withdraw(v,'suspend',reason)
            if v not in self.invalid:
                # A delayed failure must never displace the current successor.
                self.record('disqualify',v,reason)
                self.invalid.add(v)
        return dict(version=v,repair=attempt,assessed=verdict)

    def trends(self, version=None):
        """Compare reruns only within a matching evaluation configuration."""
        series={}
        for at,v,raw in self.db.execute(
                "SELECT at,version,data FROM events WHERE kind='benchmark' AND (? IS NULL OR version=?) ORDER BY seq",
                (version,version)):
            row=json.loads(raw)
            if not version and row['versions'][0]!=v:
                continue  # one benchmark is recorded against each participating version
            config={k:row[k] for k in ('model','mode','tasks','budget','os','pairs','versions')}
            config['runner']=row.get('runner')
            cohort=series.setdefault(key(config),dict(config,runs=0,first_at=at))
            delta=row['treatment']-row['baseline']
            cohort.setdefault('first_delta',delta)
            cohort.update(runs=cohort['runs']+1,last_at=at,last_delta=delta,
                          baseline=row['baseline'],treatment=row['treatment'],
                          delta_change=delta-cohort['first_delta'] if cohort['runs']>0 and config['runner'] else None)
        return sorted(series.values(),key=lambda row:row['last_at'],reverse=True)[:20]

    def followups(self, version=None):
        """Oldest verified repairs first, across sessions and historical versions."""
        rows=self.db.execute("""
            SELECT count(*) OVER (), v.version, v.at, json_extract(v.data,'$.repair'), json_extract(v.data,'$.path')
            FROM events AS v
            WHERE v.kind='verified' AND (? IS NULL OR v.version=?)
            AND NOT EXISTS (SELECT 1 FROM events AS a WHERE a.version=v.version
                AND a.kind='assessment' AND json_extract(a.data,'$.repair')=json_extract(v.data,'$.repair'))
            ORDER BY v.seq LIMIT 100""",(version,version))
        now=time.time_ns()
        return [dict(pending_total=count,version=v,repair=attempt,path_digest=path,verified_at=at,
                     age_days=max(0,(now-at)//86400000000000)) for count,v,at,attempt,path in rows]

    def outcomes(self, version=None):
        """Calendar-month cohorts. Never label file equality as task success."""
        cohorts = {}
        attempts = {}
        for at,kind,v,actor,raw in self.db.execute(
                """SELECT at,kind,version,actor,data FROM events
                   WHERE kind IN ('repair','verified','mismatch','assessment')
                   AND (? IS NULL OR version=?) ORDER BY seq""",(version,version)):
            entry=json.loads(raw)
            if kind=='repair':
                month=time.strftime('%Y-%m',time.gmtime(at/1e9))
                group=cohorts.setdefault((v,month),dict(version=v,month=month,attempts=0,
                    sessions=set(),readbacks=0,mismatches=0,passed=0,failed=0,untrusted=0))
                group['sessions'].add(actor)
                group['attempts']+=1
                attempts[entry['id']]=(group,entry,actor,set())
                continue
            item=attempts.get(entry['repair'])
            if not item:
                continue
            group,plan,owner,seen=item
            if group['version']!=v or kind in seen:
                continue
            seen.add(kind)
            if kind=='assessment':
                packet=entry['packet']
                try:
                    check(packet['project']==self.project_key and packet['actor']==owner and
                          packet['operation']=='assess' and packet['version']==v and
                          packet['repair']==entry['repair'] and packet['after']==plan['target'] and
                          packet['before']==plan['source'] and packet['path']==plan['path'] and
                          packet['verdict'] in ('pass','fail'),'receipt binding failed')
                    verify_signature(packet,entry['proof'])
                    group['passed' if packet['verdict']=='pass' else 'failed']+=1
                except (ValueError,KeyError,TypeError,OSError,subprocess.SubprocessError):
                    group['untrusted']+=1
            elif owner==actor:
                group['readbacks' if kind=='verified' else 'mismatches']+=1
        result=[]
        for group in cohorts.values():
            group['sessions']=len(group['sessions'])
            group['unassessed']=group['attempts']-group['passed']-group['failed']
            result.append(group)
        return result

    def tool(self, d):
        action, v = d['action'], d.get('version')
        rights = self.rights()
        if action == 'list' and 'inspect' not in rights:
            return dict(session=self.actor, rights=rights)
        needed = {'use':'use','propose':'propose','counterexample':'propose'}.get(action,'inspect')
        check(needed in rights, 'experience permission denied')
        if action == 'trends':
            return self.trends(v)
        if action == 'followups':
            return self.followups(v)
        if action == 'outcomes':
            return self.outcomes(v)
        if action == 'list':
            result = self.inventory()
            result.update(session=self.actor, rights=rights)
            if 'input' not in d:
                result.update(followups=self.followups(v)[:12],trends=self.trends(v)[:4])
            if 'input' in d:
                check('use' in rights, 'preview requires use permission')
                result['previews'] = self.previews(d['input'])
                matched = {row['version'] for row in result['previews']}
                result['active'] = [item for item in result['active'] if item['version'] in matched]
            return result
        if action == 'history':
            return [dict(seq=s, at=t, event=k, version=i, actor=a, data=json.loads(x) if k != 'proposal' else self.status(i))
                    for s, t, k, i, a, x in self.db.execute(
                        "SELECT * FROM events WHERE kind NOT IN ('cursor','success') AND (? IS NULL OR version=?) ORDER BY seq DESC LIMIT 60", (v, v))]
        if action == 'propose':
            return self.propose(d)
        if action == 'use':
            c = self.candidate(v, True)
            text = d.get('input', '')
            result = transform(c['steps'], text) if c['steps'] else c['lesson']
            self.record('use', v, dict(input=key(text), output=key(result), different_session=self.actor != c['author']))
            return dict(version=v, output=result)
        if action == 'counterexample':
            c = self.candidate(v, True)
            check(c['steps'], 'reference material requires human correction')
            r = evaluate(c, [d])
            check(not r['passed'], 'example agrees')
            self.record('dispute', v, r)
            return {'status': 'pending human review'}
        raise ValueError('unsupported tool action')


def settings():
    return os.getenv('AGENT_CONFIG') or Path(os.getenv('XDG_CONFIG_HOME') or Path.home() / '.config') / 'agent'


def reviewer_bundle(args):
    """Runs on the reviewer's machine. No signing identity is inferred or generated."""
    op,challenge,cases_or_log,identity,key_path=args[:5]
    check(re.fullmatch('[A-Za-z0-9_.@+-]+',identity),'invalid reviewer')
    packet=json.loads(Path(challenge).read_text())
    if op=='sign-review':
        cases=json.loads(Path(cases_or_log).read_text())
        if packet['review'].get('private'):
            packet=complete_private_request(packet,cases)
        replay_packet(packet,cases)
    else:
        check(packet['protocol']=='blood-experience-v1' and packet['operation']=='assess','wrong challenge')
        check(args[5] in ('pass','fail'),'specify pass or fail')
        evidence=Path(cases_or_log).read_bytes()
        check(evidence.strip(),'empty test evidence')
        packet.update(verdict=args[5],evidence=hashlib.sha256(evidence).hexdigest())
    check(sys.stdin.isatty(),'interactive reviewer confirmation required')
    print(encode(packet),file=sys.stderr)
    token=op+' '+key(packet)
    print('Review the project, changes and test evidence. Type '+token+' to sign.',file=sys.stderr)
    check(input()==token,'cancelled')
    signed=subprocess.run(['/usr/bin/ssh-keygen','-Y','sign','-n','blood-experience-v1','-f',
                           str(Path(key_path).resolve(strict=True))],input=(encode(packet)+'\n').encode(),
                          stdout=subprocess.PIPE,check=True,timeout=120)
    return dict(packet=packet,proof=dict(reviewer=identity,signature=signed.stdout.decode()))


def run(args):
    os.umask(0o077)
    if not args or args[0] in ('-h', '--help'):
        return "blood-experience private-challenge VERSION | followups [VERSION] | trends [VERSION] | outcomes [VERSION] | sign-review CHALLENGE CASES REVIEWER KEY | approve-bundle FILE | outcome-challenge VERSION REPAIR | sign-outcome PACKET TEST_LOG REVIEWER KEY pass|fail | import-outcome FILE | list | history [ID] | show ID | review ID CASES.json | challenge ID | verify-challenge PACKET CASES | approve ID REVIEWER SIGNATURE_FILE | rollback ID | revoke ID | suspend ID CASES.json | grant SESSION RIGHTS MINUTES | bench TASKS.json [MODEL] [MODE]"
    if args[0] in ('sign-review','sign-outcome'):
        return reviewer_bundle(args)
    if args[0] == 'verify-challenge':
        return replay_packet(json.loads(Path(args[1]).read_text()),json.loads(Path(args[2]).read_text()))
    if args[0] == 'agent':
        _, config, root, log, op = args
        actor = 'session-' + key(str(Path(log).resolve()))
        d = json.loads(sys.stdin.buffer.read(262145))
    else:
        config, root, actor, op = settings(), os.getcwd(), 'local-reviewer', args[0]
        if op == 'bench':
            import runpy
            return runpy.run_path(str(Path(__file__).with_name('experience_bench.py')))['bench'](
                Journal, config, root, args[1:])
    j = Journal(config, root, actor)
    with j.db:
        if args[0] == 'agent':
            if op == 'context':
                if os.environ.get('BLOOD_EXPERIENCE_CONTEXT') == 'off' or 'inspect' not in j.rights():
                    return None
                active = j.inventory(True)
                if not active:
                    return None
                months = j.outcomes()
                by_version = {}
                for row in months:
                    by_version[row['version']]=row
                pending=j.followups()
                active_ids={c['version'] for c in active}
                recent=[row for row in j.trends() if row['model']!='fixture' and row['runner']
                        and set(row['versions'])==active_ids][:2]
                return dict(procedures=active, paired_evaluations=recent, pending_assessments=pending[0]["pending_total"] if pending else 0,
                            oldest_pending_days=pending[0]['age_days'] if pending else None,
                            latest_outcomes=[by_version[item['version']] for item in active
                            if item['version'] in by_version], preview='Call experience list with input to preview matching transformations. Validate the proposed output before using it.')
            if op == 'resolve':
                return j.resolve(d)
            if op == 'verify':
                return j.verify(d)
            if op == 'match':
                return j.match_read(d)
            if op == 'observe':
                return j.observe(log)
            if op == 'tool':
                return j.tool(d)
            check('propose' in j.rights(), 'proposal permission denied')
            if op == 'learn':
                skill = d.get('skill') or {}
                check(isinstance(skill, dict), 'invalid skill')
                body = skill.get('body') or skill.get('text')
                lesson = string(d['memory'])
                if d.get('context'):
                    lesson += '\nContext: ' + string(d['context'])
                if body:
                    lesson += '\nProcedure: ' + string(body)
                return j.propose(dict(lesson=lesson, name=skill.get('name')))
            if op == 'skill':
                check(d['action'] in ('create', 'save', 'update'), 'use blood-experience revoke for active procedures')
                return j.propose(dict(name=d['name'], lesson=d.get('body') or d.get('text')))
            raise ValueError('unknown operation')
        if op=='private-challenge':
            return j.private_request(args[1])
        if op=='outcome-challenge':
            return j.outcome_packet(args[1],args[2])
        if op=='import-outcome':
            return j.assess(json.loads(Path(args[1]).read_text()))
        if op=='approve-bundle':
            receipt=json.loads(Path(args[1]).read_text())
            v=j.check_bundle(receipt)
            check(sys.stdin.isatty() and sys.stdout.isatty(),'interactive terminal required')
            print(encode(dict(packet=receipt['packet'],reviewer=receipt['proof']['reviewer'])))
            j.db.commit()
            confirmation='approve '+v
            check(input('Type '+confirmation+' to confirm > ')==confirmation,'cancelled')
            fresh=Journal(config,root,actor)
            with fresh.db:
                return fresh.accept_bundle(receipt)
        if op in ('list', 'history','outcomes','followups','trends'):
            return j.tool(dict(action=op, version=args[1] if len(args) > 1 else None))
        if op == 'grant':
            check(sys.stdin.isatty() and sys.stdout.isatty(), 'interactive terminal required')
            who, rights, minutes = args[1:]
            j.db.commit()
            confirmation = ' '.join(args)
            check(input('Type '+confirmation+' to confirm > ') == confirmation, 'cancelled')
            fresh=Journal(config,root,actor)
            with fresh.db:
                return fresh.grant(who, [] if rights == 'none' else rights.split(','), int(minutes))
        v = args[1]
        c = j.candidate(v)
        if op == 'challenge':
            return j.packet(v)
        if op == 'show':
            return dict(candidate=c, status=j.status(v), review=j.latest('review', v))
        if op in ('review', 'suspend'):
            cases = json.loads(Path(args[2]).read_text())
            if op == 'review':
                return j.review(v, cases)
            verdict = evaluate(c, cases)
            check(verdict['passed'] < verdict['total'], 'no failing examples')
            return j.withdraw(v, op, verdict)
        check(op in ('approve', 'rollback', 'revoke'), 'unknown action')
        check(sys.stdin.isatty() and sys.stdout.isatty(), 'interactive terminal required')
        proof = None
        if op == 'approve':
            check(len(args) == 4, 'approve ID REVIEWER SIGNATURE_FILE')
            proof = dict(reviewer=args[2], signature=Path(args[3]).read_text())
            verify_signature(j.packet(v), proof)
        print(encode(dict(project=str(project(root)), proposal=c, review=j.latest('review', v),
                          reviewer=proof['reviewer'] if proof else None)))
        j.db.commit()
        confirmation = op + ' ' + v
        check(input('Type ' + confirmation + ' to confirm > ') == confirmation, 'cancelled')
        fresh=Journal(config,root,actor)
        with fresh.db:
            return fresh.activate(v, proof) if op == 'approve' else fresh.withdraw(v, op)


if __name__ == '__main__':
    try:
        answer = run(sys.argv[1:])
        if answer is not None:
            print(encode(answer))
    except (subprocess.SubprocessError, ValueError, IndexError, TypeError, KeyError, OSError, EOFError, sqlite3.Error) as exc:
        print('Experience request rejected:', str(exc)[:300], file=sys.stderr)
        sys.exit(2)
