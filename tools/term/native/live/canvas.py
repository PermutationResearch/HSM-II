"""The native board and the web view share shape IDs and undo stacks."""
import copy
import json
import math
import os
from pathlib import Path
import re
import subprocess
import tempfile
import uuid

KINDS = {"rect", "ellipse", "arrow", "ink", "text", "image"}
STYLES = {"color", "fill", "fontSize", "opacity", "strokeWidth"}
EDGES = {"left": (0, 0), "centerX": (0, .5), "right": (0, 1),
         "top": (1, 0), "centerY": (1, .5), "bottom": (1, 1)}


def check(ok, message):
    if not ok:
        raise ValueError(message)


def number(v):
    check(type(v) in (int, float) and math.isfinite(v), "expected a finite number")
    return v


def points(shape):
    return [tuple(float(n) for n in p.split(",")) for p in shape["points"]]


def bounds(s, rotated=True):
    x, y = s.get("x", 0), s.get("y", 0)
    w, h = s.get("w", 0), s.get("h", 0)
    if s["kind"] == "ink":
        px, py = zip(*points(s))
        x, y = min(px), min(py)
        w, h = max(px) - x, max(py) - y
    if s["kind"] == "text":
        size = s.get("fontSize", 16)
        w, h = len(s.get("text", "")) * size * .6, size * 1.2
        y -= size
    if w < 0:
        x, w = x + w, -w
    if h < 0:
        y, h = y + h, -h
    if rotated and s.get("rotation"):
        a = math.radians(s["rotation"])
        c, d = abs(math.cos(a)), abs(math.sin(a))
        rw, rh = w*c+h*d, w*d+h*c
        return [x+(w-rw)/2, y+(h-rh)/2, rw, rh]
    return [x, y, w, h]


def validate(s):
    check(s.get("kind") in KINDS, "unknown shape kind")
    check(isinstance(s.get("id"), str) and s["id"], "expected a non-empty shape id")
    for k in ("x", "y", "w", "h", "rotation", "fontSize", "opacity", "strokeWidth"):
        if k in s:
            number(s[k])
    check(0 <= s.get("opacity", 1) <= 1 and s.get("fontSize", 16) > 0 and s.get("strokeWidth", 2) >= 0, "invalid style")
    for k in ("color", "fill"):
        if s.get(k):
            check(re.fullmatch(r"#[0-9a-fA-F]{6}|currentColor|none|transparent", s[k]), "expected #RRGGBB, currentColor or none")
    if s["kind"] == "ink":
        check(s.get("points") and all(len(p) == 2 and all(math.isfinite(x) for x in p) for p in points(s)), "expected ink points as x,y strings")
    if s["kind"] == "text":
        check(isinstance(s.get("text"), str), "expected text")
    if s["kind"] == "image":
        check(s.get("src", "").startswith("data:image/"), "expected an embedded image")


def shift(s, dx, dy):
    if s["kind"] == "ink":
        s["points"] = [f"{x+dx},{y+dy}" for x, y in points(s)]
    else:
        s["x"], s["y"] = s.get("x", 0)+dx, s.get("y", 0)+dy


def apply(items, op):
    name = op["op"]
    if name == "add":
        s = dict(op["shape"])
        s.setdefault("id", uuid.uuid4().hex)
        if s.get("kind") != "ink":
            s.setdefault("x", 0)
            s.setdefault("y", 0)
            if s["kind"] != "text":
                s.setdefault("w", 100)
                s.setdefault("h", 60)
        validate(s)
        check(not any(x["id"] == s["id"] for x in items), "duplicate id " + s["id"])
        items.append(s)
        return
    ids = op.get("ids", [op.get("id")])
    check(isinstance(ids, list) and ids and all(isinstance(i,str) and i for i in ids), "expected id or ids")
    selected = [s for s in items if s["id"] in ids or s.get("group") in ids]
    check(all(any(i in (s["id"], s.get("group")) for s in selected) for i in ids), "unknown shape or group")
    if name == "delete":
        items[:] = [s for s in items if s not in selected]
    elif name == "group":
        key = op.get("group") or uuid.uuid4().hex
        check(isinstance(key,str) and len(selected)>1 and not any(s["id"]==key for s in items), "invalid group")
        for s in selected:
            s["group"] = key
    elif name == "ungroup":
        for s in selected:
            s.pop("group", None)
    elif name == "align":
        axis, ratio = EDGES[op["edge"]]
        boxes = [bounds(s) for s in selected]
        start = min(b[axis] for b in boxes)
        end = max(b[axis]+b[axis+2] for b in boxes)
        for s,b in zip(selected, boxes):
            dist = start + ratio*(end-start) - b[axis] - ratio*b[axis+2]
            shift(s, 0 if axis else dist, dist if axis else 0)
    elif name == "order":
        where = op["where"]
        check(where in ("front","back","forward","backward"), "invalid order")
        rest = [s for s in items if s not in selected]
        if where in ("front","back"):
            items[:] = rest + selected if where=="front" else selected + rest
        else:
            by = 1 if where=="forward" else -1
            for s in (reversed(selected) if by==1 else selected):
                i = items.index(s)
                j = i+by
                if 0 <= j < len(items) and items[j] not in selected:
                    items[i], items[j] = items[j], s
    else:
        for s in selected:
            if name == "move":
                shift(s, number(op.get("dx",0)), number(op.get("dy",0)))
            elif name == "resize":
                w,h = number(op["w"]),number(op["h"])
                if s["kind"] == "ink":
                    x,y,ow,oh = bounds(s,False)
                    s["points"] = [f"{x+(a-x)*w/(ow or 1)},{y+(b-y)*h/(oh or 1)}" for a,b in points(s)]
                elif s["kind"] == "text":
                    s["fontSize"] = h / 1.2
                else:
                    s.update(w=w,h=h)
            elif name == "rotate":
                s["rotation"] = (s.get("rotation",0)+number(op["degrees"]))%360
            elif name == "style":
                check(set(op["style"]) <= STYLES, "unknown style")
                s.update(op["style"])
            elif name == "text":
                check(s["kind"]=="text","use retype to change the shape kind")
                s["text"] = op["text"]
            elif name == "retype":
                s["kind"] = op["kind"]
                if "text" in op:
                    s["text"] = op["text"]
                s.setdefault("w", 100)
                s.setdefault("h", 60)
            else:
                raise ValueError("unknown operation "+name)
            validate(s)


def board(action, args, ctl, bindir):
    path = Path(args["file"])
    check(path.is_absolute(), "expected an absolute canvas path")
    path = path.resolve()
    doc = json.loads(path.read_text()) if path.exists() else {"items":[]}
    items = doc["items"]
    hist = doc.setdefault("history", {"past":[], "future":[]})
    def identify(rows):
        seen = set()
        for i,s in enumerate(rows):
            if not s.get("id"):
                s["id"] = "legacy-"+str(i)
            validate(s)
            check(s["id"] not in seen, "duplicate id")
            seen.add(s["id"])
    identify(items)
    def summary():
        return {k:[x["label"] for x in hist[k]] for k in ("past","future")}
    if action == "read":
        return {"items":[dict({k:v for k,v in s.items() if k!="src"}, box=bounds(s)) for s in items], "history":summary()}
    if action == "shot":
        area = args.get("area")
        if not area:
            boxes = [bounds(s) for s in items] or [[0,0,800,450]]
            x,y = (min(b[i] for b in boxes)-20 for i in (0,1))
            area = dict(x=x,y=y,w=max(b[0]+b[2] for b in boxes)-x+20,h=max(b[1]+b[3] for b in boxes)-y+20)
        check(all(math.isfinite(number(area[k])) for k in "xywh") and min(area["w"],area["h"])>0, "invalid area")
        shot = {"area":area,"items":[dict(s,box=bounds(s,False)) for s in items]}
        return subprocess.check_output([bindir/"blood-render"], input=json.dumps(shot).encode(), timeout=8).decode()
    if action == "edit":
        ops = args["ops"]
        check(isinstance(ops,list) and ops, "empty edit")
        prior = copy.deepcopy(items)
        for op in ops:
            apply(items, op)
        hist["past"].append({"items":prior,"label":", ".join(op["op"] for op in ops)})
        hist["past"] = hist["past"][-50:]
        hist["future"] = []
    elif action == "history":
        choice = args["action"]
        if choice=="list":
            return summary()
        check(choice in ("undo","redo"), "invalid history operation")
        src,dst = (hist["past"], hist["future"]) if choice=="undo" else (hist["future"],hist["past"])
        check(src, "nothing to "+choice)
        prev = src.pop()
        dst.append(dict(label=prev["label"],items=items))
        items = doc["items"] = prev["items"]
        identify(items)
    else:
        raise ValueError("expected read, edit, history or shot")
    # Only commit a fully validated batch.
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as f:
        json.dump(doc,f,allow_nan=False,separators=(",",":"))
    os.replace(f.name,path)
    result = {"ids":[s["id"] for s in items], "history":summary()}
    try:
        ctl("browser","refresh-canvas",str(path))
        if args.get("open"):
            result["pane"] = ctl("browser","canvas",str(path),"--tab")
    except Exception as e:
        result["refreshError"] = str(e)
    return result
