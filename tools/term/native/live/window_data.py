"""Window-local document and SQLite operations. One instance per window VM."""
import codecs
import math
from pathlib import Path
import re
import sqlite3
import stat
import tempfile
import time


def require(flag, reason):
    if not flag:
        raise ValueError(reason)


def outline(lines):
    headings = []
    fence = None
    for n, text in enumerate(lines, 1):
        if fence:
            if re.fullmatch(r' {0,3}' + fence[0] + '{' + str(len(fence)) + r',}\s*', text):
                fence = None
            continue
        start = re.match(r' {0,3}(`{3,}|~{3,})', text)
        if start:
            fence = start[1]
            continue
        heading = re.match(r' {0,3}(#{1,6})[ \t]+(.+)', text)
        if heading:
            title = re.sub(r'\s+#+\s*$', '', heading[2]).strip()
            title = re.sub(r'\[([^]]+)\]\([^)]+\)', r'\1', title)
            headings.append(dict(title=title.replace('**','').replace('`',''), level=len(heading[1]), line=n))
    return headings


def document(op, args):
    path = Path(args['path']).resolve()
    spec = args.get('opts') or {}
    exists = path.exists()
    require(exists or op == 'write', 'no such document')
    require(not exists or path.is_file(), 'expected a regular document')
    raw = path.read_bytes() if exists else b''
    encoding = 'utf-8-sig' if raw.startswith(codecs.BOM_UTF8) else 'utf-8'
    text = raw.decode(encoding)
    lines = text.splitlines(keepends=True)
    if op == 'read':
        start = spec.get('from', 1) - 1
        count = spec.get('lines', len(lines))
        require(start >= 0 and count >= 0, 'invalid document range')
        return ''.join(lines[start:start+count])
    if op == 'save':
        return True
    if op == 'outline':
        return outline(lines)
    if op == 'search':
        query = args['text']
        require(query, 'empty query')
        return [dict(line=i,column=m.start()+1,text=row.rstrip('\r\n'))
                for i,row in enumerate(lines,1) for m in re.finditer(re.escape(query),row)]
    if op == 'write':
        result, start, end = args['text'], 0, len(text)
    elif op == 'append':
        result, start, end = text+args['text'], len(text), len(text)
    elif op == 'edit' and 'find' in spec:
        find = spec['find']
        require(find and find in text, 'no matching text')
        start = text.index(find)
        end = (text.rindex(find) if spec.get('all') else start) + len(find)
        result = text.replace(find,spec['replace'],-1 if spec.get('all') else 1)
    elif op == 'edit':
        if 'heading' in spec:
            headings = outline(lines)
            found = [h for h in headings if h['title'] == spec['heading']]
            require(len(found) == 1, 'missing or ambiguous heading')
            parent = found[0]
            at = next((h['line'] for h in headings if h['line'] > parent['line']
                       and h['level'] <= parent['level']), len(lines)+1)
            insert = spec['append']
        else:
            at, insert = spec['line'], spec['insert']
        require(1 <= at <= len(lines)+1, 'invalid insertion point')
        start = end = sum(map(len,lines[:at-1]))
        result = text[:start]+insert+text[start:]
    else:
        raise ValueError('unknown document operation')
    if result != text or not exists:
        with tempfile.NamedTemporaryFile(dir=path.parent,delete=False) as temp:
            tmp = Path(temp.name)
            try:
                temp.write(result.encode(encoding))
                temp.flush()
                require(path.exists()==exists and (not exists or path.read_bytes()==raw),'document changed')
                if exists:
                    tmp.chmod(stat.S_IMODE(path.stat().st_mode))
                tmp.replace(path)
            finally:
                tmp.unlink(missing_ok=True)
    first = text[:start].count('\n')+1
    changed = result[start:end+len(result)-len(text)]
    return {'from':first,'to':first+max(0,len(changed.splitlines())-1)}


def cell(value):
    if isinstance(value,bytes):
        return dict(blob=list(value))
    if isinstance(value,int) and abs(value)>2**53-1:
        return dict(integer=str(value))
    if isinstance(value,float) and not math.isfinite(value):
        return dict(real=str(value))
    return value


class Databases:
    def __init__(self):
        self.handles = {}

    def call(self, op, args):
        opts = args.get('opts') or {}
        if op=='open':
            require(len(self.handles)<32,'database limit reached')
            writable = opts.get('read_only') is False
            uri = Path(args['path']).resolve(strict=True).as_uri()+('?mode=rw' if writable else '?mode=ro')
            db = sqlite3.connect(uri,uri=True,timeout=2,isolation_level=None,cached_statements=0)
            handle = len(self.handles)+1
            self.handles[handle] = (db,writable)
            return handle
        db,writable = self.handles[args['id']]
        if op=='tables':
            return [row[0] for row in db.execute("SELECT name FROM main.sqlite_master WHERE type IN ('table','view') AND name NOT GLOB 'sqlite_*' ORDER BY name")]
        if op=='schema':
            row = db.execute("SELECT sql FROM main.sqlite_master WHERE name=? AND type IN ('table','view')",(args['table'],)).fetchone()
            require(row,'unknown table')
            return row[0]
        require(op=='query' or (op=='exec' and writable),'database is read only')
        limit = opts.get('limit',1000)
        require(isinstance(limit,int) and 0<=limit<=100000,'invalid row limit')
        deadline = time.monotonic()+5
        def authorize(code, arg, func, schema, trigger):
            if code in (sqlite3.SQLITE_ATTACH,sqlite3.SQLITE_DETACH):
                return sqlite3.SQLITE_DENY
            if op=='query' and code not in (sqlite3.SQLITE_SELECT,sqlite3.SQLITE_READ,sqlite3.SQLITE_FUNCTION,sqlite3.SQLITE_RECURSIVE):
                return sqlite3.SQLITE_DENY
            return sqlite3.SQLITE_OK
        db.set_authorizer(authorize)
        db.set_progress_handler(lambda: int(time.monotonic()>deadline),10000)
        try:
            cur = db.execute(args['sql'])
            if op=='exec':
                return None
            require(cur.description,'expected a row-producing query')
            rows = []
            for _ in range(limit):
                row = cur.fetchone()
                if row is None:
                    break
                rows.append([cell(c) for c in row])
            return dict(columns=[col[0] for col in cur.description],rows=rows)
        finally:
            db.set_authorizer(None)
            db.set_progress_handler(None,0)
