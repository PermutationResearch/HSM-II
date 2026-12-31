"""Client-side bridge. Nested ctl calls must never block the app's server loop."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import uuid
import time

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE))
from canvas import board, check
from panels import Panels
from schedule import Scheduler
from window_data import document, Databases

databases = Databases()

BTERM, SOCKET = sys.argv[1:3]
BIN = Path(BTERM).parent
ENV = dict(os.environ, HSM_TERM_SOCKET=SOCKET)
ENV["PATH"] = str(BIN)+":/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"


def ctl(*words):
    check(words and words[0] not in ("lua", "canvas", "account", "share", "remote", "restart-app"),
          "unavailable command")
    check(not any(w in ("--control","--file") for w in words), "cannot redirect the window connection")
    p = subprocess.run([BTERM,"ctl",*map(str,words)],env=ENV,capture_output=True,text=True,timeout=8)
    check(p.returncode == 0, p.stderr.strip() or "terminal command failed")
    text = p.stdout.rstrip("\n")
    if "--json" in words:
        return json.loads(text)
    return text


def settings():
    result = {}
    for line in ctl("settings").splitlines():
        k, _, value = line.partition(" = ")
        try:
            result[k] = json.loads(value)
        except ValueError:
            continue
    for line in ctl("settings","catalog").splitlines():
        key, page, kind, default = line.split("\t",3)
        result[key] = {"value":result.get(key),"type":kind,"page":page,"default":default}
    return result


def configure(args):
    known = settings()
    patch = {}
    def visit(obj, path=""):
        for key, value in obj.items():
            if isinstance(value,dict):
                visit(value,path+key+".")
                continue
            k = (path+key).split(".")[-1]
            check(k in known and k not in patch,"unknown or repeated setting "+k)
            prefix = (path+key).split(".")[:-1]
            if prefix:
                check(len(prefix)==1 and prefix[0].casefold()==known[k]["page"].casefold(),"unexpected page for "+k)
            patch[k] = value
    visit(args)
    words = ["configure"]
    for k,v in patch.items():
        words.extend([k, v if isinstance(v,str) else json.dumps(v)])
    if patch:
        ctl(*words)
    now = settings()
    return {"current":{k:now[k]["value"] for k in patch},"undo":{k:known[k]["value"] for k in patch}}


def plugins():
    return [line.split("\t")[0] for line in ctl("plugin","status").splitlines() if "\tloaded\t" in line]


def plugin(name):
    check(name in plugins() and "/" not in name, "not a loaded local plugin")
    root = Path.home()/".config/bterm/plugins"
    folder = (root/name).resolve()
    entry = None
    if (folder/"plugin.json").exists():
        entry = json.loads((folder/"plugin.json").read_text()).get("window")
    if (folder/"plugin.toml").exists():
        match = re.search(r'(?m)^\s*window\s*=\s*"([^"]+)"',(folder/"plugin.toml").read_text())
        if match:
            entry = match[1]
    check(entry and entry.endswith(".luau"), "no local Luau window entry")
    f = (folder/entry).resolve()
    check(folder in f.parents, "not a local window entry")
    allowed = root/(".allowed-"+name)
    caps = allowed.read_text().split() if allowed.exists() else []
    return {"source":f.read_text(),"fs":"fs" in caps,"process":"process" in caps}


pool = ThreadPoolExecutor(max_workers=4)
jobs = {}

def verify_check(source, event, state):
    params = {"source":source, "event":event, "state":state}
    vm = subprocess.run([BIN/"blood-lua",HERE/"check.luau"],input="return "+literal(params)+"\n",
                        env=ENV,capture_output=True,text=True,timeout=0.35)
    check(vm.returncode==0 and vm.stdout.startswith("="), "check: "+vm.stdout[1:240])
    data=json.loads(vm.stdout[1:])
    return data.get("result"), data["state"]


def alert(title, message):
    script='on run argv\n display notification (item 2 of argv) with title (item 1 of argv)\nend run'
    subprocess.run(["/usr/bin/osascript","-e",script,"--",title,message],capture_output=True,timeout=3,check=True)


panels=Panels(ctl,board,BIN)


def desktop(args):
    method=args["method"]
    options=args.get("opts",{})
    check(isinstance(options,dict),"invalid desktop options")
    for field in ("placeholder","action","title","value","body","id"):
        check(field not in options or isinstance(options[field],str),"invalid "+field)
    if method=="pick":
        items=options["items"]
        check(isinstance(items,list) and items and all(isinstance(i,dict) and isinstance(i.get("label"),str)
              and all(isinstance(i.get(k,""),str) for k in ("detail","group"))
              and isinstance(i.get("current",False),bool) for i in items),"invalid choices")
    if ctl("window-hostless")=="yes":
        if method in ("pick","prompt"):
            return None
        return False
    if method=="copy":
        subprocess.run(["/usr/bin/pbcopy"],input=args["text"].encode(),timeout=3,check=True)
        return True
    check(method in ("notify","remove","prompt","pick"),"unknown desktop operation")
    try:
        response=subprocess.run([BIN/"blood-dialog"],input=json.dumps(args).encode(),
                                capture_output=True,timeout=18,check=True)
    except subprocess.TimeoutExpired:
        return None if method in ("pick","prompt") else False
    return json.loads(response.stdout)[0]


def effect(op,args):
    if op=="desktop":
        return desktop(args)
    if op=="panel":
        return panels.call(args["method"],args)
    if op in ("doc","db"):
        if "path" in args and not Path(args["path"]).is_absolute():
            panes = ctl("ls","--json")
            focus = next((p for p in panes if p.get("focused") or p.get("active")),None)
            args["path"] = str(Path((focus or {}).get("cwd") or Path.cwd())/args["path"])
        if op=="doc":
            return document(args["method"],args)
        return databases.call(args["method"],args)
    if op=="hosts":
        result=subprocess.run([BTERM,"ctl","remote","hosts"],env=ENV,capture_output=True,text=True,timeout=5)
        check(result.returncode==0,"host listing unavailable")
        return result.stdout.splitlines()
    if op=="all_tasks":
        result=[]
        for path in schedule_dir().glob("*.json"):
            try:
                data=json.loads(path.read_text())
                if data.get("owner")==SOCKET:
                    result.extend({k:v for k,v in t.items() if not k.startswith("_")} for t in data["tasks"])
            except (OSError, ValueError, KeyError):
                continue
        return result
    if op=="clock":
        return time.monotonic()*1000
    if op=="schedule":
        return scheduler.action(args["action"],args)

    if op in ("start","watch"):
        check(len(jobs)<32, "await a pending process first")
        key=uuid.uuid4().hex
        jobs[key]=pool.submit(effect,"process" if op=="start" else "wait",args)
        return key
    if op=="join":
        return jobs.pop(args["id"]).result(timeout=13)
    if op=="decode":
        return json.loads(args["text"])
    if op=="ctl":
        return ctl(*args)
    if op=="settings":
        return settings()
    if op=="configure":
        return configure(args)
    if op=="focused":
        return next((row.split()[0] for row in ctl("ls").splitlines() if "*" in row),None)
    if op=="plugins":
        return plugins()
    if op=="plugin":
        return plugin(args["name"])
    if op.startswith("canvas_"):
        return board(op[7:],args,ctl,BIN)
    if op=="read":
        return Path(args["path"]).read_text()
    if op=="list":
        return sorted(f.name for f in Path(args["path"]).iterdir())
    if op=="write":
        Path(args["path"]).write_text(args["text"])
        return True
    if op=="process":
        options = args.get("opts") or {}
        argv = args["argv"]
        check(isinstance(argv,list) and argv,"expected a command vector")
        p = subprocess.run(argv, input=options.get("stdin",""),cwd=options.get("cwd"),
                           capture_output=True,env=ENV,text=True,timeout=min(12,options.get("timeout_ms",8000)/1000))
        return {"status":p.returncode,"stdout":p.stdout,"stderr":p.stderr}
    if op=="wait":
        end=time.monotonic()+min(12,args.get("seconds",8))
        while time.monotonic()<end:
            pane=str(args["id"])
            row=next((r for r in ctl("ls","--json") if pane in (str(r["pane"]),str(r["window"])+"."+str(r["pane"]))),None)
            if not row or row["state"] not in ("streaming","working","running","busy"):
                return row
            time.sleep(.12)
        raise ValueError("agent is still working")
    raise ValueError("unknown host function")


def literal(value):
    # String bytes are data even if an effect returns untrusted terminal text.
    if isinstance(value,str):
        return '"'+re.sub(r'[\x00-\x1f"\\]',lambda m:'\\%03d'%ord(m[0]),value)+'"'
    if value is None:
        return "nil"
    if isinstance(value,list):
        return "tern.json.array({"+",".join(literal(x) if x is not None else "tern.json.null" for x in value)+"})"
    if isinstance(value,dict):
        return "{"+",".join("["+literal(k)+"]="+(literal(v) if v is not None else "tern.json.null") for k,v in value.items())+"}"
    return json.dumps(value,allow_nan=False)


def evaluate(worker, source):
    answer = source
    while True:
        worker.stdin.write("return "+literal(answer)+"\n")
        worker.stdin.flush()
        line=worker.stdout.readline()
        check(line,"Luau VM stopped or timed out")
        if line.startswith("="):
            return line[1:].strip()
        check(line.startswith("?"),line[1:].strip())
        try:
            v=json.loads(line[1:])
            result=effect(v["op"],v["args"])
            check(len(json.dumps(result).encode()) <= 1048576, "effect result exceeds 1 MiB")
            answer={"value":result}
        except Exception as err:
            answer={"error":str(err)}


def schedule_dir():
    return Path.home()/".local/state/bterm/schedules"/hashlib.sha256(SOCKET.encode()).hexdigest()[:24]


def local_turn(prompt, data):
    result=subprocess.run(["/usr/bin/swift", HERE/"reminder.swift"],input=json.dumps(dict(prompt=prompt,data=data)),
                          capture_output=True,text=True,timeout=18,env=ENV)
    check(result.returncode==0 and result.stdout.strip(),"local model unavailable")
    return result.stdout.strip()


def restore():
    folder=schedule_dir()
    if not folder.is_dir():
        return
    for _ in range(120):
        try:
            if Path(SOCKET).is_socket():
                ctl("ls")
                break
        except Exception:
            pass
        time.sleep(.25)
    else:
        return
    for file in folder.glob("*.json"):
        try:
            entry=json.loads(file.read_text())
            if entry.get("owner") != SOCKET:
                continue
            if any(not item.get('done') and not item['paused'] for item in entry['tasks']):
                lua(entry['window'],"return true")
        except Exception:
            continue


def serve(fd,session):
    global scheduler
    scheduler=Scheduler(schedule_dir(),session,verify_check,ctl,alert,SOCKET,local_turn)
    identity=os.stat(SOCKET).st_ino
    for task in scheduler.tasks:
        if not task.get("done") and not task["paused"] and task.get("check"):
            scheduler.fire(task, {"ev":"resume"},time.time())
            scheduler.save()
    listener=socket.socket(fileno=fd)
    address=listener.getsockname()
    listener.settimeout(1)
    expiry = time.monotonic()+900
    worker=subprocess.Popen([BIN/"blood-lua", HERE/"window.luau"],stdin=subprocess.PIPE,stdout=subprocess.PIPE,
                            text=True,env=ENV)
    try:
        while time.monotonic()<expiry and Path(SOCKET).exists() and os.stat(SOCKET).st_ino==identity and worker.poll() is None:
            if scheduler.tick():
                expiry=time.monotonic()+900
            try:
                conn,_=listener.accept()
            except socket.timeout:
                continue
            with conn:
                conn.settimeout(23)
                source=conn.makefile("rb").read()
                if not source:
                    break
                try:
                    result="="+evaluate(worker,source.decode())
                except Exception as err:
                    result="!"+str(err)
                conn.sendall(result.encode())
                expiry=time.monotonic()+900
    finally:
        worker.stdin.close()
        worker.wait(timeout=3)
        listener.close()
        Path(address).unlink(missing_ok=True)


def lua(session,source):
    # Each chat and profile gets a distinct VM, including after an app upgrade.
    scope=(SOCKET,os.stat(SOCKET).st_ino,session,os.stat(BIN/"blood-lua").st_ino)
    root=Path("/tmp")/("blood-lua-"+str(os.getuid()))
    root.mkdir(mode=0o700,exist_ok=True)
    check(root.stat().st_uid==os.getuid() and not root.stat().st_mode & 0o077, "invalid private VM directory")
    path=root/hashlib.sha256(repr(scope).encode()).hexdigest()[:32]
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(23)
        try:
            client.connect(str(path))
        except (FileNotFoundError,ConnectionRefusedError):
            path.unlink(missing_ok=True)
            with socket.socket(socket.AF_UNIX) as server:
                server.bind(str(path))
                server.listen(4)
                fd=server.fileno()
                subprocess.Popen([sys.executable,"-I",__file__,BTERM,SOCKET,"serve",str(fd),session],pass_fds=(fd,),
                                 stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,
                                 start_new_session=True,cwd=str(Path.home()))
                client.connect(str(path))
        client.sendall(source.encode())
        client.shutdown(socket.SHUT_WR)
        result=client.makefile("rb").read().decode()
        check(result.startswith("="),result[1:] or "window worker stopped")
        return result[1:]


def main(args):
    if args[0]=="restore":
        return restore()
    if args[0]=="serve":
        return serve(int(args[1]),args[2])
    if args[0]=="lua":
        check(len(args)==3 and args[2],"lua SESSION CODE")
        print(lua(args[1],args[2]))
        return
    if args[0]=="browser" and args[1]=="draw":
        file,kind,x,y,*more=args[2:]
        shape={"kind":kind,"x":int(x),"y":int(y)}
        if kind=="text":
            shape["text"]=" ".join(more)
        else:
            shape.update(w=int(more[0]),h=int(more[1]))
        request={"file":str(Path(file).resolve()),"ops":[{"op":"add","shape":shape}]}
        if kind=="move":
            for s in reversed(board("read",request,ctl,BIN)["items"]):
                a,b,w,h=s["box"]
                if a<=int(x)<=a+w and b<=int(y)<=b+h:
                    request["ops"]=[{"op":"move","id":s["id"],"dx":shape["w"],"dy":shape["h"]}]
                    break
            else:
                raise ValueError("no shape at those coordinates")
        board("edit",request,ctl,BIN)
        return
    check(len(args)==3 and args[0]=="canvas","canvas read|edit|history|shot JSON")
    result=board(args[1],json.loads(args[2]),ctl,BIN)
    print(result if isinstance(result,str) else json.dumps(result,separators=(",",":")))


if __name__=="__main__":
    try:
        main(sys.argv[3:])
    except Exception as err:
        sys.exit("Blood live: "+str(err))
