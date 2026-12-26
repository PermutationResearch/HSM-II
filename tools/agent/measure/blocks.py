#!/usr/bin/env python3
"""Compares `block_end` and `tool_folds` (blockspan.blood) with what tree-sitter
says, on files of public repositories.

    pip install tree-sitter-language-pack    # here only, never in the program
    python3 measure/blocks.py [LANGUAGE...] [--show N [--singles]] [--ref COMMIT]

`--ref` measures the functions as they were in that commit. Needs git, blood and
the network."""

import collections
import hashlib
import subprocess
import sys
from pathlib import Path

from tree_sitter_language_pack import get_parser

HERE = Path(__file__).resolve().parent.parent
WORK = Path("/tmp/blockspan")
FILES = 20
SINGLES = False

# language: (file endings, repositories)
CORPUS = {
    "rust": ([".rs"], ["BurntSushi/ripgrep"]),
    "python": ([".py"], ["psf/requests", "pallets/flask"]),
    "javascript": ([".js", ".mjs", ".cjs"], ["expressjs/express", "lodash/lodash"]),
    "typescript": ([".ts"], ["colinhacks/zod"]),
    "tsx": ([".tsx", ".jsx"], ["radix-ui/primitives"]),
    "go": ([".go"], ["gin-gonic/gin"]),
    "java": ([".java"], ["google/gson"]),
    "c": ([".c", ".h"], ["redis/redis"]),
    "cpp": ([".cpp", ".cc", ".hpp"], ["fmtlib/fmt", "google/leveldb"]),
    "csharp": ([".cs"], ["JamesNK/Newtonsoft.Json"]),
    "ruby": ([".rb"], ["sinatra/sinatra", "jekyll/jekyll"]),
    "php": ([".php"], ["composer/composer"]),
    "swift": ([".swift"], ["Alamofire/Alamofire"]),
    "kotlin": ([".kt"], ["square/okhttp"]),
    "scala": ([".scala"], ["typelevel/cats"]),
    "lua": ([".lua"], ["nvim-lua/plenary.nvim"]),
    "bash": ([".sh"], ["nvm-sh/nvm", "bats-core/bats-core", "rbenv/ruby-build", "Bash-it/bash-it"]),
    "zig": ([".zig"], ["zigtools/zls"]),
    "dart": ([".dart"], ["flutter/samples"]),
    "objc": ([".m"], ["AFNetworking/AFNetworking"]),
    "elixir": ([".ex", ".exs"], ["phoenixframework/phoenix"]),
    "clojure": ([".clj"], ["ring-clojure/ring"]),
    "vue": ([".vue"], ["element-plus/element-plus"]),
    "svelte": ([".svelte"], ["huntabyte/shadcn-svelte"]),
    "sql": ([".sql"], ["theory/pgtap", "pgvector/pgvector"]),
    "yaml": ([".yaml", ".yml"], ["actions/starter-workflows", "kubernetes/examples"]),
}

# Nodes that only hold a list of others, and are not a block to anchor on.
LISTS = {
    "block", "statements", "statement_list", "body_statement", "source_file",
    "module", "program", "compilation_unit", "translation_unit", "chunk",
    "document", "source", "stylesheet", "then", "import_list", "keywords", "statement_block_list",
    "stream", "block_node", "block_mapping", "block_sequence",
}

HARNESS = """namespace agent

pub struct Failed { why: str }

pub fn one_of(words: [str], word: str) -> bool {
    for w in words { if w == word { return true } }
    false
}

fn main() -> u8 needs { std.sys.Fs, std.sys.Stdio } {
    let list = std.sys.Fs.read_text("/tmp/blockspan/list") ?? ""
    for path in std.text.lines(list) {
        let text = std.sys.Fs.read_text(path) ?? continue
        let lines = [l.clone() for l in std.text.lines(text)]
        let out: str = "F $path\\n"
        for n in 1..lines.len() + 1 {
            let end = match (try block_end(lines, n@PATH@)) { .Ok(e) => e, .Err(_) => 0u64 }
            out.push("B $n $end\\n")
        }
        for f in tool_folds(lines@PATH@, 4, 6) { out.push("D ${f.0 + 1} ${f.1 + 1}\\n") }
        let _ = try std.sys.Stdio.write_out(out)
    }
    0
}
"""


def run(*args, **kw):
    return subprocess.run(args, check=True, capture_output=True, text=True, **kw).stdout


def corpus(lang):
    ends, repos = CORPUS[lang]
    found = []
    for repo in repos:
        folder = WORK / "repos" / repo.replace("/", "_")
        if not folder.exists():
            run("git", "clone", "-q", "--depth", "1", f"https://github.com/{repo}", str(folder))
        for path in folder.rglob("*"):
            if path.suffix not in ends or not path.is_file() or path.is_symlink():
                continue
            try:
                lines = path.read_text().count("\n")
            except (UnicodeDecodeError, OSError):
                continue
            if 80 <= lines <= 1200 and ".min." not in path.name:
                found.append(path)
    # The same files at every run.
    found.sort(key=lambda p: hashlib.sha256(str(p.relative_to(WORK)).encode()).hexdigest())
    return found[:FILES]


def build(ref):
    folder = WORK / "harness"
    folder.mkdir(parents=True, exist_ok=True)

    def source(name):
        if ref:
            return run("git", "-C", str(HERE), "show", f"{ref}:./{name}")
        return (HERE / name).read_text()

    text = source("blockspan.blood")
    (folder / "blockspan.blood").write_text(text)
    takes_path = "path: str" in text
    (folder / "harness.blood").write_text(HARNESS.replace("@PATH@", ", path" if takes_path else ""))
    for name in ["package.blood", "package.lock"]:
        (folder / name).write_text((HERE / name).read_text())
    made = subprocess.run(["blood", "build", "-o", "bm"], cwd=folder, capture_output=True, text=True)
    if made.returncode:
        sys.exit(made.stdout + made.stderr)
    return folder / "bm"


def ours(binary, files):
    (WORK / "list").write_text("".join(f"{f}\n" for f in files))
    ends, folds, at = {}, {}, None
    for line in run(str(binary)).splitlines():
        kind, rest = line.split(" ", 1)
        if kind == "F":
            at = rest
            ends[at], folds[at] = {}, []
        elif kind == "B":
            n, e = rest.split()
            ends[at][int(n) - 1] = int(e) - 1
        else:
            a, b = rest.split()
            folds[at].append((int(a) - 1, int(b) - 1))
    return ends, folds


def walk(node):
    yield node
    for child in node.named_children:
        yield from walk(child)


def nodes_of(lang, data):
    """(type, first row, first column, last row) of every named node."""
    out = []
    data_lines = data.split(b"\n") + [b""]

    def add(tree, source, offset=0):
        for node in walk(tree.root_node):
            if node == tree.root_node:
                continue
            (r0, c0), (r1, c1) = node.start_point, node.end_point
            # An end before the first character of a line is on the line before.
            if r1 > r0 and not data_lines[r1 + offset][:c1].strip():
                r1 -= 1
                while r1 > r0 and not data_lines[r1 + offset].strip():
                    r1 -= 1
            # The YAML grammar gives a mapping the comments that follow it.
            if lang == "yaml":
                while r1 > r0 and data_lines[r1 + offset].strip()[:1] in (b"", b"#"):
                    r1 -= 1
            braced = source[node.start_byte : node.start_byte + 1] == b"{"
            if node.type in LISTS and not braced:
                continue
            out.append((node.type, r0 + offset, c0, r1 + offset))

    tree = get_parser(lang).parse(data)
    add(tree, data)
    if lang in ("vue", "svelte"):
        inner = {"script_element": "typescript", "style_element": "css"}
        for node in walk(tree.root_node):
            if node.type == "raw_text" and node.parent.type in inner:
                part = data[node.start_byte : node.end_byte]
                add(get_parser(inner[node.parent.type]).parse(part), part, node.start_point[0])
    return out


def truth(lang, lines, nodes):
    """For each row that begins a node, the last row of the largest one."""
    indent = [len(l) - len(l.lstrip()) for l in lines]
    begins = collections.defaultdict(list)
    for kind, r0, c0, r1 in nodes:
        if r0 < len(lines) and c0 == len(lines[r0][: indent[r0]].encode()):
            begins[r0].append((kind, r1))
    out = {}
    for row, here in begins.items():
        first = lines[row].strip()
        if not first or first[0] in ")}]":
            continue
        kind, end = max(here, key=lambda x: x[1])
        if "comment" in kind:
            if not (lang == "rust" and first.startswith(("///", "/**"))):
                continue
        if lang == "rust" and (first.startswith(("#[", "///", "/**"))):
            # An outer attribute or doc comment stands for its item.
            later = [
                (r, max(e for _, e in begins[r]))
                for r in sorted(begins)
                if r > row and indent[r] == indent[row] and not lines[r].strip().startswith(("#[", "//", "/*", "*"))
            ]
            if not later:
                continue
            end = later[0][1]
        out[row] = end
    return out


def comment_rows(nodes):
    out = set()
    for kind, r0, _, r1 in nodes:
        if "comment" in kind:
            out.update(range(r0, r1 + 1))
    return out


def measure(lang, files, ends, folds, show):
    count = collections.Counter()
    shown = 0
    for f in files:
        data = f.read_bytes()
        lines = data.decode().split("\n")
        nodes = nodes_of(lang, data)
        real = truth(lang, lines, nodes)
        for row, end in real.items():
            got = ends[str(f)].get(row, -1)
            multi = end > row
            right = got == end if multi else got < 0
            key = "multi" if multi else "single"
            count[key] += 1
            count[key + "_right"] += right
            if not right and multi == (not SINGLES) and show:
                if shown < show:
                    print(f"  {f}:{row + 1} tree {end + 1} ours {got + 1 if got >= 0 else 'none'}: {lines[row].strip()[:90]}")
                    shown += 1
        by_start = collections.defaultdict(set)
        for _, r0, _, r1 in nodes:
            by_start[r0].add(r1)
        comments = comment_rows(nodes)
        for a, b in folds[str(f)]:
            count["folds"] += 1
            # A header of several lines: the node begins where `) {` came from.
            head = a - 1
            if lines[head].strip().startswith(")"):
                while head > 0 and not (
                    len(lines[head]) - len(lines[head].lstrip()) <= len(lines[a - 1]) - len(lines[a - 1].lstrip())
                    and lines[head].strip()[:1] not in ("", ")")
                ):
                    head -= 1
            right = (
                all(r in comments for r in range(a, b + 1))
                or bool(by_start[head] & {b, b + 1})
                or b in by_start[a]
            )
            count["folds_right"] += right
            if not right and show and shown < 2 * show:
                print(f"  {f}: fold {a + 1}-{b + 1}, tree ends {sorted(by_start[a - 1])[-5:]}: {lines[a - 1].strip()[:90]}")
                shown += 1
        for kind, r0, _, r1 in nodes:
            if ("function" in kind or "method" in kind or kind in ("func_literal", "def")) and r1 - r0 >= 8:
                count["bodies"] += 1
                inside = sum(min(b, r1) - max(a, r0) + 1 for a, b in folds[str(f)] if a <= r1 and b >= r0)
                count["bodies_folded"] += inside * 2 >= r1 - r0
    return count


def rate(count, key):
    return f"{100 * count[key + '_right'] / count[key]:5.1f}% of {count[key]:5d}" if count[key] else "      none"


def main():
    global SINGLES
    args = sys.argv[1:]
    if "--singles" in args:
        args.remove("--singles")
        SINGLES = True
    ref = show = None
    if "--ref" in args:
        k = args.index("--ref")
        ref = args[k + 1]
        del args[k : k + 2]
    if "--show" in args:
        k = args.index("--show")
        show = int(args[k + 1])
        del args[k : k + 2]
    WORK.mkdir(exist_ok=True)
    binary = build(ref)
    print(f"{'language':11} {'multi-line blocks':>18} {'one line refused':>18} {'folds that are blocks':>22} {'long functions folded':>22}")
    for lang in args or CORPUS:
        files = corpus(lang)
        ends, folds = ours(binary, files)
        count = measure(lang, files, ends, folds, show or 0)
        done = f"{100 * count['bodies_folded'] / count['bodies']:5.1f}% of {count['bodies']:4d}" if count["bodies"] else "none"
        print(f"{lang:11} {rate(count, 'multi'):>18} {rate(count, 'single'):>18} {rate(count, 'folds'):>22} {done:>22}  ({len(files)} files)", flush=True)


main()
