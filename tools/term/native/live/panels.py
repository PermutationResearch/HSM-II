"""Pane-backed window documents, canvas panels and whiteboard transactions."""
import json
import os
from pathlib import Path
import re
import sys
import tempfile
import uuid


def checked(ok, why):
    if not ok:
        raise ValueError(why)


def lines(node):
    if isinstance(node, str):
        return node.splitlines()
    if not isinstance(node, dict):
        return []
    props=node.get('p',node)
    title=next((props[k] for k in ('text','md','head','label','title') if isinstance(props.get(k),str)), '')
    result=title.splitlines()
    for child in node.get('c',node.get('children',[])):
        result.extend(lines(child))
    return result


def content(doc):
    rows=lines(doc.get('view',doc.get('md','')))
    return rows[doc.get('scroll',0):]


def display(path):
    """Render inert text only. Terminal escapes in user content are never interpreted."""
    import select
    import tty
    tty.setraw(0)
    stamp=None
    sys.stdout.write('\033[?1049h\033[?25l')
    try:
        while True:
            size=os.get_terminal_size()
            key=path.stat().st_mtime_ns,size
            if key!=stamp:
                doc=json.loads(path.read_text())
                rows=content(doc)
                dock=lines(doc.get('dock'))
                height=max(1,size.lines-len(dock)-1)
                rows=[doc['title']]+rows[:height]+['']*max(0,height-len(rows))+dock
                clean=[re.sub(r'[\x00-\x1f\x7f-\x9f]', ' ',row)[:max(1,size.columns-1)] for row in rows]
                sys.stdout.write('\033[H\033[2J'+'\r\n'.join(clean[:size.lines]))
                sys.stdout.flush()
                stamp=key
            if select.select([0],[],[],.16)[0]:
                keypress=os.read(0,256)
                if not keypress or keypress in (b'\x03',b'\x04'):
                    break
    finally:
        sys.stdout.write('\033[?25h\033[?1049l')


def patch_node(node,path,change):
    names=path.split('.')
    for i,name in enumerate(names):
        checked(isinstance(node,dict) and name,'invalid canvas path')
        children=node.setdefault('children' if 'children' in node else 'c',[])
        found=next((n for n,v in enumerate(children)
                    if str(v.get('key',v.get('id',n)))==name),None)
        if i+1<len(names):
            checked(found is not None,'missing parent')
            node=children[found]
        elif change is False:
            checked(found is not None,'missing node')
            children.pop(found)
        else:
            checked(isinstance(change,dict),'expected node')
            if not name.isdigit() and not ('id' in change or 'key' in change):
                change=dict(change,key=name)
            if found is None:
                children.append(change)
            else:
                children[found]=change


def update(doc,change):
    checked(not ('view' in change and 'md' in change),'supply view or md, never both')
    if 'view' in change:
        checked(isinstance(change['view'],dict) and change['view'].get('key')!='__canvas','invalid canvas root')
        doc.pop('md',None)
    if 'md' in change:
        checked(isinstance(change['md'],str),'expected markdown')
        doc.pop('view',None)
    for field in ('title','about','view','dock','md'):
        if field in change:
            doc[field]=change[field]
    checked(isinstance(doc['title'],str) and doc['title'].strip(),'missing panel title')
    for path,value in change.get('set',{}).items():
        patch_node(doc['view'],path,value)
    doc['scroll']=0


class Panels:
    def __init__(self,ctl,board,bindir):
        self.ctl,self.board,self.bin=ctl,board,bindir
        self.root=Path.home()/'.local/state/bterm/documents'
        self.entries={}

    def open(self,kind,spec,owner):
        self.root.mkdir(mode=0o700,parents=True,exist_ok=True)
        file=self.root/(uuid.uuid4().hex+dict(canvas='.json',whiteboard='.canvas',note='.md')[kind])
        how=spec.get('how','beside')
        prev=next((r['pane'] for r in self.ctl('ls','--json') if r.get('focused')),None)
        target=spec.get('target',prev)
        direction=spec.get('dir','down' if how=='below' else 'right')
        checked(direction in ('left','right','up','down'),'bad direction')
        checked(how in ('default','beside','split','below','tab'),'unsupported placement')
        if kind=='canvas':
            doc=dict(owner=owner,about='')
            update(doc,spec)
            file.write_text(json.dumps(doc))
            program=['/usr/bin/python3','-IB',str(Path(__file__).resolve()),str(file)]
        elif kind=='note':
            title=spec['title']
            checked(title and '\n' not in title,'invalid note title')
            file.write_text('# '+title+'\n\n'+spec['markdown'])
            program=[str(self.bin/'look'),str(file)]
        else:
            file.write_text('{"items":[]}')
            program=None
        if program:
            cmd=['new-tab'] if how=='tab' else ['split','down' if direction in ('up','down') else 'right',target]
            ident=self.ctl(*cmd,'--',*program)
        else:
            flags=['--tab'] if how=='tab' else ['--down'] if direction=='down' else []
            ident=self.ctl('browser','canvas',str(file),*flags)
        rows=self.ctl('ls','--json')
        match=re.search(r'(\d+)$',ident)
        pane=int(match[1]) if match else next(r['pane'] for r in rows if r.get('focused'))
        row=next(r for r in rows if r['pane']==pane)
        self.entries[pane]=(kind,file,row['kept'])
        if direction in ('up','left') and how!='tab':
            self.ctl('drop-pane',pane,target,'swap')
        if spec.get('focus') is False and prev:
            self.ctl('focus',prev)
        return pane

    def call(self,op,args):
        owner=args.get('owner','carly')
        if op=='open':
            return self.open(args['kind'],args.get('spec') or {},owner)
        live={(row['pane'],row['kept']) for row in self.ctl('ls','--json')}
        self.entries={i:e for i,e in self.entries.items() if (i,e[2]) in live}
        if op=='list':
            return [dict(pane=i,**{k:v for k,v in json.loads(f.read_text()).items() if k in ('title','owner','about')})
                    for i,(kind,f,_) in self.entries.items() if kind=='canvas']
        pane=args.get('pane')
        if pane is None:
            ids=[i for i,e in self.entries.items() if e[0]=='whiteboard']
            checked(len(ids)==1,'select a whiteboard')
            pane=ids[0]
        if op=='get' and (pane not in self.entries or self.entries[pane][0]!='canvas'):
            return None
        kind,file,_=self.entries[pane]
        if op in ('read','edit'):
            checked(kind=='whiteboard','not a whiteboard')
            return self.whiteboard(file,op,args)
        checked(kind=='canvas','not a canvas')
        doc=json.loads(file.read_text())
        if op=='get':
            return dict(doc,pane=pane)
        checked(owner=='carly' or doc['owner']==owner,'canvas belongs to another plugin')
        if op=='set':
            update(doc,args['change'])
        elif op=='reveal':
            target=args['target']
            counts={}
            for i,line in enumerate(lines(doc.get('view',doc.get('md','')))):
                found=re.match(r'^#{1,6}\s+(.+)',line)
                if not found:
                    continue
                title=found[1].strip()
                slug=re.sub(r'[^\w -]','',title.lower()).replace(' ','-')
                n=counts.get(slug,0)
                counts[slug]=n+1
                slug=slug+('-'+str(n) if n else '')
                if target.get('heading')==title or ('anchor' in target and
                        re.sub('^#?(user-content-)?','',target['anchor'])==slug):
                    doc['scroll']=i
                    break
            else:
                return False
        else:
            raise ValueError('unknown panel action')
        with tempfile.NamedTemporaryFile('w',dir=self.root,delete=False) as tmp:
            json.dump(doc,tmp)
        os.replace(tmp.name,file)
        return True

    def whiteboard(self,file,op,args):
        from canvas import STYLES
        def run(name,**extra):
            return self.board(name,dict(file=str(file),**extra),self.ctl,self.bin)
        def shapes():
            result=[]
            for s in run('read')['items']:
                s['type']=s.pop('kind')
                result.append(s)
            return result
        if op=='read':
            q=args.get('query') or {}
            rows=shapes()
            if 'ids' in q:
                rows=[r for r in rows if r['id'] in q['ids'] or r.get('group') in q['ids']]
            if 'area' in q:
                a=q['area']
                def overlaps(box):
                    x,y,w,h=box
                    return x+w>=a['x'] and y+h>=a['y'] and x<=a['x']+a['w'] and y<=a['y']+a['h']
                rows=[r for r in rows if overlaps(r['box'])]
            return dict(shapes=rows[:max(0,min(q.get('max_shapes',200),2000))])
        refs,ops,removed,touched={},[],[],set()
        fields={'move':{'dx','dy'},'resize':{'w','h'},'rotate':{'degrees'},'delete':set(),
                'text':{'text'},'style':{'style'},'group':{'group'},'ungroup':set(),
                'order':{'by'},'align':{'edge'},'distribute':{'axis'}}
        for raw in args['edits']:
            edit=dict(raw)
            name=edit['op']
            if name=='add':
                checked(set(edit)<=set('op type ref x y w h text points src rotation style'.split())|STYLES,'unknown add field')
                ref=edit.pop('ref',None)
                ident=uuid.uuid4().hex
                if ref:
                    checked(ref not in refs,'duplicate ref')
                    refs[ref]=ident
                edit.pop('op')
                style=edit.pop('style',{})
                checked(set(style)<=STYLES,'invalid style')
                edit.update(style)
                edit.update(kind=edit.pop('type'),id=ident)
                ops.append(dict(op='add',shape=edit))
                touched.add(ident)
            else:
                checked(name in fields and set(edit)<=fields[name]|{'op','id','ids'},'unsupported edit or field')
                ids=edit.pop('ids',None) or [edit.pop('id')]
                edit['ids']=[refs.get(k,k) for k in ids]
                if name=='delete':
                    removed.extend(edit['ids'])
                touched.update(edit['ids'])
                ops.append(edit)
        run('edit',ops=ops)
        return dict(refs=refs,shapes=[s for s in shapes() if s['id'] in touched],removed=removed,notes=[])


if __name__=='__main__':
    display(Path(sys.argv[1]))
