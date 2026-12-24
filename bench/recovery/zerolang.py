"""Pilot: recover hand-written x86-64 routines instead of compiled C.

Two sets: four pinned zerolang catalog routines (textbook checksums and hashes)
and four original routines from handwritten.py. Each probe(x) calls one routine
with a two-byte buffer [x & 255, x >> 8], length 2 and a seeded third argument.
The bytes go into a dylib unchanged, so no compiler chooses any instruction.
Truth comes from running that dylib (under Rosetta on Apple silicon). It must
agree with a separate Python implementation on every input and on extra
buffers of other lengths, and with zerolang's public tests where they exist.
The output layout matches the hard suite, so benchmark.py score and paired.py
work unchanged.
"""
import argparse
import hashlib
import json
import platform
import random
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

import handwritten
import hard
import rules
from benchmark import disassemble, run, write_json

HERE = Path(__file__).with_name("zerolang")
COMMIT = "61757c629573aae57afe42208d76773d159b7392"  # see zerolang/NOTICE.md
SIZE, NODES = 4096, 1400
# One full 64 x 64-bit product and a 1 << 64 mask fit; the hard suite keeps 2**96 and 0..63.
BITS, SHIFT = 128, 64
M64 = 2**64 - 1
MURMUR = 0xC6A4A7935BD1E995

TASK = hard.TASK.replace("700 AST", f"{NODES} AST").replace(
    "shifts 0..63, intermediate magnitudes below 2**96",
    f"shifts 0..{SHIFT}, intermediate magnitudes below 2**{BITS}").replace(
    "Recover each unsigned probe(x), 0 <= x <= 4095.",
    "Recover each unsigned probe(x), 0 <= x <= 4095. probe(x) is one x86-64 System V call\n"
    "of the routine shown: rdi points to the two bytes [x & 255, x >> 8], rsi = 2,\n"
    "rdx = the seed printed with the probe; probe(x) is the full 64-bit rax.")


def fnv1a_64(data, seed):
    h = seed
    for byte in data:
        h = ((h ^ byte) * 0x100000001B3) & M64
    return h


def hash64_fast(data, seed):
    h = ((len(data) * MURMUR) & M64) ^ seed
    whole = len(data) - len(data) % 8
    for i in range(0, whole, 8):
        h = ((h ^ int.from_bytes(data[i:i+8], "little")) * MURMUR) & M64
        h = ((h ^ (h >> 47)) * MURMUR) & M64
    for byte in data[whole:]:
        h = ((h ^ byte) * MURMUR) & M64
    h = ((h ^ (h >> 47)) * MURMUR) & M64
    return h ^ (h >> 47)


def adler_seed(rng):
    return rng.randrange(1, 65521) | rng.randrange(65521) << 16


# Reference answers in the hard-suite rule language. Each proves its task is
# solvable within the node and 2**96 limits and serves as the exact control.
CRC_RULE = """c = {seed} ^ 4294967295
for i in range(16):
    if i % 8 == 0:
        c = c ^ ((x >> i) % 256)
    c = (c >> 1) ^ (3988292384 if c % 2 else 0)
return c ^ 4294967295"""
ADLER_RULE = """a = ({seed} % 65536 + x % 256) % 65521
b = ({seed} // 65536 + a) % 65521
a = (a + x // 256) % 65521
b = (b + a) % 65521
return b * 65536 + a"""
FNV_RULE = """h = {seed} ^ (x % 256)
h = (((h % 16777216) << 40) + h * 435) % 18446744073709551616
h = h ^ (x // 256)
h = (((h % 16777216) << 40) + h * 435) % 18446744073709551616
return h"""
MURMUR_RULE = """h = {start}
for i in range(3):
    if i < 2:
        h = h ^ ((x >> (8 * i)) % 256)
    else:
        h = h ^ (h >> 47)
    h = (h * 1540483477 + ((h * 3332679571) % 4294967296 << 32)) % 18446744073709551616
return h ^ (h >> 47)"""

# name: (pinned code.hex SHA-256, independent oracle, seed generator, reference rule)
ROUTINES = {
    "crc32": ("ea8e7b51634ac81a839d1e62309316be29511f73fd91d43fa98e6782c73f83e7",
              zlib.crc32, lambda rng: rng.getrandbits(32), CRC_RULE.format),
    "adler32": ("d7d2c99b59b7864c93f2fed6c18619c35404e1265795617d9cf754bf31965c95",
                zlib.adler32, adler_seed, ADLER_RULE.format),
    "fnv1a_64": ("1e513a2071260cab3c2640c56d24ae5f8a9f045d916c4a910a0bab7316c247a2",
                 fnv1a_64, lambda rng: rng.getrandbits(64), FNV_RULE.format),
    "hash64_fast": ("dfb44fc1c44ad4cce07e2251b3efa5fea65a73337b24bc5631d11e61e4f3f631",
                    hash64_fast, lambda rng: rng.getrandbits(64),
                    lambda seed: MURMUR_RULE.format(start=((2 * MURMUR) & M64) ^ seed)),
}

# folder, routines, provenance label
SETS = {
    "zerolang": (HERE, ROUTINES, f"vercel-labs/zerolang@{COMMIT}"),
    "handwritten": (Path(__file__).with_name("handwritten"), handwritten.ROUTINES,
                    "bench/recovery/handwritten.py"),
}
EXTRA_LENGTHS = (0, 1, 3, 8, 9, 23)

CALL = """import ctypes, json, sys
f = ctypes.CDLL(sys.argv[1]).probe
f.argtypes, f.restype = [ctypes.c_char_p, ctypes.c_uint64, ctypes.c_uint64], ctypes.c_uint64
seed, size = int(sys.argv[2]), int(sys.argv[3])
grid = [f(bytes((x & 255, x >> 8)), 2, seed) for x in range(size)]
extra = [f(bytes.fromhex(data), len(data) // 2, given) for data, given in json.loads(sys.argv[4])]
print(json.dumps({"grid": grid, "extra": extra}))
"""


def code_bytes(folder, name, pin):
    """Return the routine's bytes after checking the pin and contiguous offsets."""
    text = (folder / name / "code.hex").read_bytes()
    if hashlib.sha256(text).hexdigest() != pin:
        raise ValueError(f"{name}: code.hex differs from the pinned digest")
    code = b""
    for line in text.decode().splitlines():
        body = line.split(";", 1)[0].strip()
        if not body:
            continue
        offset, _, data = body.partition(":")
        if int(offset, 16) != len(code):
            raise ValueError(f"{name}: offset {offset} is not contiguous")
        code += bytes.fromhex(data)
    return code


def public_cases(folder, name):
    """Yield (input bytes, seed, expected) from zerolang's two test layouts, if present."""
    path = folder / name / "public.json"
    for case in json.loads(path.read_text())["cases"] if path.exists() else []:
        if "input_hex" in case:
            yield bytes.fromhex(case["input_hex"]), case["seed"], case["expected"]
        else:
            yield (bytes.fromhex(case["buf_hex"]), int(case["seed_hex"], 16),
                   int(case["expected_rax_hex"], 16))


def x86_runner():
    if platform.machine() == "x86_64":
        return [sys.executable]
    if sys.platform == "darwin":
        return ["arch", "-x86_64", "/usr/bin/python3"]
    raise ValueError("needs an x86-64 host or Rosetta")


def link(directory, code):
    """Wrap the exact bytes as the only function in an x86-64 shared library."""
    symbol = "_probe" if sys.platform == "darwin" else "probe"
    listing = ",".join(f"0x{b:02x}" for b in code)
    (directory / "probe.s").write_text(f".text\n.globl {symbol}\n{symbol}:\n.byte {listing}\n")
    path = directory / "sample"
    target = ["-arch", "x86_64", "-dynamiclib"] if sys.platform == "darwin" else ["-shared"]
    run(directory, "cc", *target, "probe.s", "-o", path)
    return path


def build_case(directory, folder, name, routine, seed, zword):
    pin, oracle, make_seed, make_rule = routine
    code = code_bytes(folder, name, pin)
    for data, given, expected in public_cases(folder, name):
        if oracle(data, given) != expected:
            raise ValueError(f"{name}: oracle disagrees with zerolang's public tests")
    path = link(directory, code)
    binary = path.read_bytes()
    digest = hashlib.sha256(binary).hexdigest()
    rows = disassemble(directory, path, binary)
    if b"".join(bytes.fromhex(row["hex"]) for row in rows) != code:
        raise ValueError(f"{name}: disassembly does not cover the routine exactly")
    rng = random.Random(f"{name}:{seed}")
    extra = [(rng.randbytes(n), make_seed(rng)) for n in EXTRA_LENGTHS]
    native = json.loads(run(directory, *x86_runner(), "-I", "-c", CALL, path, str(seed), str(SIZE),
                            json.dumps([(data.hex(), given) for data, given in extra])))
    outputs = native["grid"]
    if outputs != [oracle(bytes((x & 255, x >> 8)), seed) for x in range(SIZE)]:
        raise ValueError(f"{name}: native outputs disagree with the oracle")
    if native["extra"] != [oracle(data, given) for data, given in extra]:
        raise ValueError(f"{name}: oracle disagrees on other buffer lengths")
    reference = make_rule(seed=seed)
    if rules.evaluate(reference, SIZE, NODES, BITS, SHIFT) != outputs:
        raise ValueError(f"{name}: reference rule disagrees with the routine")
    case = {"sha256": digest, "seed": seed, "nodes": NODES, "bits": BITS, "shift": SHIFT,
            "instructions": rows}
    if zword:
        data = json.loads(run(directory, zword, "decompile", path, "probe"))
        if data["binary_id"] != digest:
            raise ValueError("Zword returned a different binary ID")
        case["zword"] = {"status": data["status"], "pseudocode": data["pseudocode"]}
    return case, outputs, reference


def build(out, seed, zword, routine_set="zerolang"):
    folder, routines, source = SETS[routine_set]
    if zword and "/" in zword:
        zword = str(Path(zword).resolve())
    rng, queries = random.Random(seed), random.Random(seed + 1)
    cases, truth, exact = {}, {}, {}
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        version = run(root, zword, "--version").strip() if zword else None
        assembler = run(root, "cc", "--version").splitlines()[0]
        for i, name in enumerate(routines, 1):
            probe = f"probe-{i:02}"
            directory = root / probe
            directory.mkdir()
            routine = routines[name]
            case, outputs, reference = build_case(directory, folder, name, routine, routine[2](rng), zword)
            case["query"] = queries.randrange(SIZE)
            cases[probe], truth[probe] = case, outputs
            row = case["instructions"][0]
            exact[probe] = {"prediction": outputs[case["query"]], "rule": reference,
                                "offset": row["offset"], "hex": row["hex"]}
    out.mkdir(parents=True, exist_ok=False)
    provenance = {"seed": seed, "architecture": "x86_64", "assembler": assembler, "zword": version,
                      "source": source, "families": dict(zip(cases, routines))}
    write_json(out / "grader.json", {"provenance": provenance, "cases": cases, "truth": truth})
    for mode in ["plain", "assisted"] if version else ["plain"]:
        public = {name: {k: v for k, v in case.items() if mode == "assisted" or k != "zword"}
                  for name, case in cases.items()}
        packet = {"task": TASK, "architecture": "x86_64", "cases": public}
        packet_id = hashlib.sha256(json.dumps(packet, sort_keys=True).encode()).hexdigest()
        response = {"packet": packet_id, "answers": {
            name: {"prediction": None, "rule": None, "offset": None, "hex": None} for name in cases}}
        write_json(out / f"{mode}.json", dict(**packet, response=response))
        lines = [TASK, "x86_64"]
        for name, probe in public.items():
            lines.append(f"{name} query={probe['query']} seed={probe['seed']}")
            lines.extend("{address} {offset} {hex} {asm}".format(**row) for row in probe["instructions"])
            if "zword" in probe:
                lines.extend([probe["zword"]["status"], probe["zword"]["pseudocode"]])
        (out / f"{mode}-1.txt").write_text("\n".join(lines) + "\n")
        if mode == "plain":
            write_json(out / "control-exact.json", {"packet": packet_id, "answers": exact})


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("directory", type=Path, help="fresh output directory")
    cli.add_argument("--seed", type=int, default=42)
    cli.add_argument("--zword", metavar="CLI", help="also generate a Zword-assisted packet")
    cli.add_argument("--set", choices=SETS, default="zerolang", help="routine set to recover")
    args = cli.parse_args()
    build(args.directory, args.seed, args.zword, args.set)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        sys.exit(f"zerolang: {error}")
