"""Fresh arithmetic probes. Each row pairs C with a separately written integer oracle."""
import platform
import tempfile
from pathlib import Path

import rules
from benchmark import compile_probe, run, write_json
from research_cases import SIZE, digest

TRAIN = [
    ("Half credit", "x/2+31", "31+(x>>1)"),
    ("Bottom field", "x&127", "x%128"),
    ("Level rebate", "x>=712?x-200:x", "x-200*(x>=712)"),
    ("Two lanes", "(x>>7)+(x&7)", "x//128+x%8"),
    ("Thirds", "(x+1)/3", "(1+x)//3"),
    ("Plateau distance", "x>35?(x<73?0:x-73):35-x", "max(0,35-x,x-73)"),
]
VALIDATION = [
    ("Quarter scale", "x*7/4", "(8*x-x)>>2"),
    ("Low byte complement", "(~x)&255", "255-x%256"),
    ("Annual allowance", "x>450?x-450:0", "max(0,x-450)"),
    ("Pair total", "(x>>5)*3+(x&31)", "x%32+3*(x//32)"),
    ("Page subtotal", "x%13+2*(x/13)", "x-11*(x//13)"),
    ("Center emphasis", "x<64?x*x:64*x", "min(x,64)*x"),
]
GROUPS = {
    "scaling": [
        ("Reverse axis", "4095-x", "4096-(x+1)"),
        ("Area", "x*x", "x*x"),
        ("Integer percent", "x*100/4095", "(100*x)//4095"),
        ("Pair count", "x*(x+1)/2", "(x*x+x)>>1"),
        ("Quarter loss", "x-x/4", "x-(x>>2)"),
        ("Nearest ten", "(x+5)/10*10", "x+5-(x+5)%10"),
        ("Nonlinear rate", "(x*x+1024)/2048", "(x*x+1024)>>11"),
        ("Full blocks", "x/32*32", "x-x%32"),
        ("Tapered area", "x*(4096-x)", "(x<<12)-x*x"),
        ("Whole days", "x/24", "x//24"),
    ],
    "fields": [
        ("Middle byte", "(x>>2)&255", "x//4%256"),
        ("Exchange halves", "(x>>6)|((x&63)<<6)", "x%64*64+x//64"),
        ("Expand low field", "(x&15)*273", "(x%16)*273"),
        ("Clear one flag", "x&~32u", "x-32*((x//32)%2)"),
        ("Force a flag", "x|128", "x+128*(x//128%2==0)"),
        ("Toggle zone", "x^768", "x+256*(3-2*(x//256%4))"),
        ("Field overlap", "(x&63)&(x>>6)", "(x%64)&(x//64)"),
        ("Keep edges", "x&0xf0f", "(x//256)*256+x%16"),
        ("Upper duplicate", "x|((x>>8)<<12)", "x+(x//256)*4096"),
        ("Channel mismatch", "(x>>6)^(x&63)", "(x//64)^(x%64)"),
    ],
    "decisions": [
        ("Entry threshold", "x>=932", "1 if x>931 else 0"),
        ("Minimum charge", "x<23?23:x", "max(x,23)"),
        ("Closed interval", "x>=413&&x<=917", "1 if 412<x<918 else 0"),
        ("Even premium", "x%2?x:x+17", "x+17*(x%2==0)"),
        ("Bounded gauge", "x<30?30:(x>307?307:x)", "max(30,min(307,x))"),
        ("Free first item", "x?x*8-8:0", "8*max(0,x-1)"),
        ("Divisible bonus", "x%5==0?9:3", "3+6*(x%5==0)"),
        ("Two slopes", "x>1000?x*2-1000:x", "x+max(0,x-1000)"),
        ("Band toggle", "x&64?x/2:x*2", "2*x if x//64%2==0 else x//2"),
        ("Zero exception", "x?4096/x:4096", "4096//max(1,x)"),
    ],
    "paired fields": [
        ("Rectangle", "(x&63)*(x>>6)", "(x%64)*(x//64)"),
        ("Higher sample", "(x&63)>(x>>6)?x&63:x>>6", "max(x%64,x//64)"),
        ("Ordered pair", "(x&63)<(x>>6)", "1 if x%64<x//64 else 0"),
        ("Column offset", "(x&31)*13+x/32", "13*(x%32)+(x>>5)"),
        ("Two digit number", "(x&15)+10*((x>>4)&15)", "10*(x//16%16)+x%16"),
        ("Combined area", "(x&63)*(x&63)+(x>>6)*(x>>6)", "(x%64)*(x%64)+(x//64)*(x//64)"),
        ("Relative position", "(x&63)+63-(x>>6)", "63-x//64+x%64"),
        ("Equal components", "(x&63)==(x>>6)", "1 if x%64==x//64 else 0"),
        ("Variable bucket", "(x>>4)/((x&15)+1)", "(x//16)//(1+x%16)"),
        ("Coarse blend", "((x>>6)*7+(x&63))/8", "(7*(x//64)+x%64)>>3"),
    ],
    "compositions": [
        ("Minute dial", "x/60*100+x%60", "x+40*(x//60)"),
        ("Daily slot", "x/15%24", "x%360//15"),
        ("Round robin", "(x+11)%48", "(x%48+11)%48"),
        ("Decimal tens", "x/10%10", "x%100//10"),
        ("Week boundary", "x%7>=5?7-x%7:0", "0 if x%7<5 else 7-(x%7)"),
        ("Double discount", "(x-x/10)*3/4", "3*(x-x//10)//4"),
        ("Partial slice", "(x%100)*8/100", "(2*(x%100))//25"),
        ("Diagonal marker", "x/25==x%25?100:x%25", "100 if x%25==x//25 else x%25"),
        ("Bucket progression", "(x/100)*(x/100)+x%100", "(x//100)*(x//100)+x%100"),
        ("Inverted shelves", "(x/12)*12+11-x%12", "x+11-2*(x%12)"),
    ],
}


def prepare(root, zword):
    out = root/"cases"
    out.mkdir(parents=True, exist_ok=False)
    if "/" in zword:
        zword = str(Path(zword).resolve())
    manifest = dict(architecture=platform.machine(), compiler=run(out, "cc", "--version").splitlines()[0],
                    zword=run(out, zword, "--version").strip(), size=SIZE, splits={})
    if manifest["architecture"] != "arm64":
        raise ValueError("This suite requires the ARM64 compiler and runtime")
    seen = set()
    groups = {"train": {"train": TRAIN}, "validation": {"validation": VALIDATION}, "test": GROUPS}
    with tempfile.TemporaryDirectory() as tmp:
        for split, families in groups.items():
            entries = manifest["splits"][split] = []
            for group, items in families.items():
                for title, c, oracle in items:
                    name = f"{split}-{len(entries)+1:02}"
                    folder = Path(tmp)/name
                    folder.mkdir()
                    case, truth = compile_probe(folder, f"return {c};", zword, size=SIZE)
                    if rules.evaluate("return "+oracle, SIZE) != truth:
                        raise ValueError(f"reference mismatch for {title}")
                    ids = {title, digest(truth), digest([r["hex"] for r in case["instructions"]])}
                    if seen & ids or not case["zword"]["pseudocode"].strip():
                        raise ValueError(f"duplicate case or missing evidence for {title}")
                    seen.update(ids)
                    case.update(name=name, title=title, group=group, truth=truth)
                    write_json(out/(name+".json"), case)
                    entries.append(dict(name=name, sha256=digest(case)))
            print(split, len(entries), flush=True)
    write_json(out/"manifest.json", manifest)
