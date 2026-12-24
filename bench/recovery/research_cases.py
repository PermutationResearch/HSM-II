"""Fixed family split for the HSM-II recovery experiment. No solver sees source."""
import hashlib
import json
import platform
import tempfile
from pathlib import Path

import hard
import rules
from benchmark import compile_probe, run, write_json

SIZE = 4096
SEED = 2107
# IDs are deliberately uninformative to the model. Test functions are new families,
# not parameter changes to the earlier suite or compositions of training cases.
HOLDOUT = [
    ("Upward rounding", "return (x+15)/16;", "return (x+15)//16"),
    ("Mirrored ramp", "unsigned r=x%64; return r<32?r:63-r;",
     "r=x%64\nreturn min(r,63-r)"),
    ("Category surcharge", "return x + (x<150?9:x<900?4:0);",
     "return x+(9 if x<150 else 4 if x<900 else 0)"),
    ("Mean of two fields", "return ((x&63)+(x>>6)+1)/2;",
     "return (x%64+x//64+1)//2"),
    ("Grid indexing", "unsigned row=x/32,col=x%32;return row*32+(row%2?31-col:col);",
     "return x if (x//32)%2==0 else (x//32)*32+31-x%32"),
    ("Quadratic penalty", "int v=(int)(x%101)-50;return v*v+3*(x/101);",
     "v=x%101-50\nreturn v*v+3*(x//101)"),
    ("Packing cost", "unsigned n=x/37,r=x%37;return n*12+(r?2+(r+3)/4:0);",
     "r=x%37\nreturn 12*(x//37)+(2+(r+3)//4 if r else 0)"),
    ("Weighted grade", "unsigned a=x&15,b=x>>4&15,c=x>>8;return (2*a+3*b+5*c+5)/10;",
     "return (2*(x%16)+3*(x//16%16)+5*(x//256)+5)//10"),
    ("Savings balance", """unsigned v=x%200;
        for(unsigned i=1;i<=5;i++) v+=(v+9)/10+i;
        return v;""", "v=x%200\nfor i in range(1,6):\n    v=v+(v+9)//10+i\nreturn v"),
    ("Longest climb", """unsigned m=0,k=0,last=9;
        for(int i=0;i<4;i++){unsigned d=x%8;x/=8;k=d>last?k+1:1;
        if(k>m)m=k;last=d;}return m;""",
     "m=0\nk=0\nprev=9\nfor i in range(4):\n    d=(x>>(3*i))%8\n    k=k+1 if d>prev else 1\n    prev=d\n    m=max(m,k)\nreturn m"),
]


def families():
    original = hard.fixtures(SEED)
    return {
        "train": [("Scale", "return 5*x+11;", "return 5*x+11"),
                  ("Saturation", "return x<471?x:471;", "return min(x,471)"),
                  original[1], original[4]],
        "validation": [("Remainder", "return x%19;", "return x%19"),
                       ("Distance to landmark", "return x<300?300-x:x-300;",
                        "return abs(x-300)"), original[2]],
        "test": HOLDOUT,
    }


def digest(obj):
    return hashlib.sha256(json.dumps(obj, sort_keys=True).encode()).hexdigest()


def prepare(out, zword):
    if "/" in zword:
        zword = str(Path(zword).resolve())
    root = Path(out)
    root.mkdir(parents=True, exist_ok=False)
    manifest = dict(architecture=platform.machine(), compiler=run(root, "cc", "--version").splitlines()[0],
                    zword=run(root, zword, "--version").strip(), size=SIZE, splits={})
    seen = set()
    with tempfile.TemporaryDirectory() as temp:
        for split, items in families().items():
            manifest["splits"][split] = []
            for i, (title, body, rule) in enumerate(items):
                name = f"{split}-{i+1:02}"
                folder = Path(temp) / name
                folder.mkdir()
                case, truth = compile_probe(folder, body, zword, size=SIZE)
                if rules.evaluate(rule, SIZE) != truth:
                    raise ValueError(f"{name}: reference mismatch")
                if title in seen or digest(truth) in seen or case["sha256"] in seen:
                    raise ValueError(f"{name}: duplicated function")
                seen.update([title, digest(truth), case["sha256"]])
                # Use a fixed input independent of outputs, common to both conditions.
                case.update(name=name, title=title, query=(731+617*i) % SIZE, truth=truth)
                write_json(root / f"{name}.json", case)
                manifest["splits"][split].append(dict(name=name, title=title, sha256=digest(case)))
    write_json(root / "manifest.json", manifest)


def load_split(root, split):
    manifest = json.loads((root / "manifest.json").read_text())
    for item in manifest["splits"][split]:
        case = json.loads((root / (item["name"]+".json")).read_text())
        if digest(case) != item["sha256"]:
            raise ValueError(f"fixture changed: {item['name']}")
        yield case
