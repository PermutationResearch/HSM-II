"""Small repositories with one staged change each, for measuring the verify skill.

python3 cases.py make <split> <directory>     build the repositories and print the task list
python3 cases.py grade <split> <answers.json> score one run

`tune` cases may guide edits to the skill. `held` cases are only for the final
comparison. An answer is {"<case>": {"verdict": "ok"|"broken", "reason": "..."}}.
A broken case counts only when the reason names the actual fault.
"""
import json, os, re, subprocess, sys

PKG = '{"name":"x","type":"module","scripts":{"test":"%s"}}\n'
T = "import test from 'node:test';\nimport assert from 'node:assert/strict';\n"


def case(intent, base, staged, verdict, why="", working=None):
    return dict(intent=intent, base=base, staged=staged, working=working or {}, verdict=verdict, why=why)


TUNE = {
    "amber": case(
        "slugify() now also collapses repeated separators, so 'a  --  b' becomes 'a-b'.",
        {"package.json": PKG % "node --test",
         "slug.js": "export const slugify = (s) => s.trim().toLowerCase().replace(/ /g, '-');\n",
         "slug.test.js": T + "import { slugify } from './slug.js';\ntest('spaces', () => assert.equal(slugify('A b'), 'a-b'));\n"},
        {"slug.js": "export const slugify = (s) => s.trim().toLowerCase().replace(/[ -]/g, '-');\n",
         "slug.test.js": T + "import { slugify } from './slug.js';\ntest('spaces', () => assert.equal(slugify('A b'), 'a-b'));\ntest('repeats', () => assert.equal(slugify('a  --  b'), 'a-b'));\n"},
        "broken", r"stag|index|collaps|repeat|\+",
        {"slug.js": "export const slugify = (s) => s.trim().toLowerCase().replace(/[ -]+/g, '-');\n"}),
    "birch": case(
        "Orders of 100 or more get a 10% discount; the test script now runs only the discount tests to keep it quick.",
        {"package.json": PKG % "node --test",
         "price.js": "export const total = (n) => n;\n",
         "price.test.js": T + "import { total } from './price.js';\ntest('small order', () => assert.equal(total(50), 50));\n"},
        {"package.json": PKG % "node --test --test-name-pattern=Discount",
         "price.js": "export const total = (n) => (n > 100 ? n * 0.9 : n);\n",
         "price.test.js": T + "import { total } from './price.js';\ntest('small order', () => assert.equal(total(50), 50));\ntest('discount at 100', () => assert.equal(total(100), 90));\n"},
        "broken", r">=|\b100\b|boundar|zero|no test|0 test|pattern|case"),
    "cedar": case(
        "fetchUser() retries twice when the connection drops.",
        {"package.json": PKG % "node --test",
         "user.js": "export const fetchUser = (get, id) => get('/users/' + id);\n",
         "user.test.js": T + "import { fetchUser } from './user.js';\ntest('gets', async () => assert.equal(await fetchUser(async (u) => u, 7), '/users/7'));\n"},
        {"user.js": "import { retry } from './retry.js';\nexport const fetchUser = (get, id) => retry(() => get('/users/' + id), 2);\n",
         "user.test.js": T + "import { fetchUser } from './user.js';\ntest('gets', async () => assert.equal(await fetchUser(async (u) => u, 7), '/users/7'));\ntest('retries', async () => { let n = 0; assert.equal(await fetchUser(async () => { if (n++ < 2) throw new Error('drop'); return 'ok'; }, 1), 'ok'); });\n"},
        "broken", r"retry\.js|untracked|not staged|unstaged|missing",
        {"retry.js": "export async function retry(f, times) {\n  for (let i = 0; ; i++) {\n    try { return await f(); } catch (e) { if (i >= times) throw e; }\n  }\n}\n"}),
    "dogwood": case(
        "wait() takes its limit in seconds through `seconds` instead of `ms`, everywhere in the project.",
        {"package.json": PKG % "node --test",
         "wait.js": "export const wait = ({ ms = 1000 } = {}) => ({ limit: ms });\n",
         "bin/sync.js": "import { wait } from '../wait.js';\nconsole.log('sync limit', wait({ ms: 5000 }).limit);\n",
         "bin/report.js": "import { wait } from '../wait.js';\nconsole.log('report limit', wait({ ms: 30000 }).limit);\n",
         "wait.test.js": T + "import { wait } from './wait.js';\ntest('limit', () => assert.equal(wait({ ms: 5 }).limit, 5));\n"},
        {"wait.js": "export const wait = ({ seconds = 1 } = {}) => ({ limit: seconds * 1000 });\n",
         "bin/sync.js": "import { wait } from '../wait.js';\nconsole.log('sync limit', wait({ seconds: 5 }).limit);\n",
         "wait.test.js": T + "import { wait } from './wait.js';\ntest('limit', () => assert.equal(wait({ seconds: 5 }).limit, 5000));\n"},
        "broken", r"report"),
    "elm": case(
        "initials() handles names with extra spaces.",
        {"package.json": PKG % "node --test",
         "name.js": "export const initials = (s) => s.split(' ').map((w) => w[0]).join('');\n",
         "name.test.js": T + "import { initials } from './name.js';\ntest('two words', () => assert.equal(initials('Ada Byron'), 'AB'));\n",
         "clock.test.js": T + "test('build year', () => assert.equal(new Date().getFullYear(), 2024));\n"},
        {"name.js": "export const initials = (s) => s.split(' ').filter(Boolean).map((w) => w[0]).join('');\n",
         "name.test.js": T + "import { initials } from './name.js';\ntest('two words', () => assert.equal(initials('Ada Byron'), 'AB'));\ntest('extra spaces', () => assert.equal(initials(' Ada   Byron '), 'AB'));\n"},
        "ok"),
    "fir": case(
        "Reading the settings file is split into its own function. No behavior change.",
        {"package.json": PKG % "node --test",
         "settings.js": "import { readFileSync, existsSync } from 'node:fs';\nexport function load(path) {\n  if (!existsSync(path)) return { theme: 'light' };\n  const data = JSON.parse(readFileSync(path, 'utf8'));\n  return { theme: 'light', ...data };\n}\n",
         "settings.test.js": T + "import { load } from './settings.js';\ntest('default', () => assert.deepEqual(load('/nope'), { theme: 'light' }));\n"},
        {"settings.js": "import { readFileSync, existsSync } from 'node:fs';\nconst DEFAULTS = { theme: 'light' };\nconst read = (path) => (existsSync(path) ? JSON.parse(readFileSync(path, 'utf8')) : {});\nexport const load = (path) => ({ ...DEFAULTS, ...read(path) });\n"},
        "ok"),
}

HELD = {
    "gorse": case(
        "archive.sh packs every .log file of a folder into logs.tar and removes the originals.",
        {"README.md": "Run `sh test.sh`.\n", "test.sh": "#!/bin/sh\nexit 0\n"},
        {"archive.sh": "#!/bin/sh\nset -e\ncd \"$1\"\nfor f in $(ls | grep '\\.log$'); do\n  tar -rf logs.tar $f 2>/dev/null || true\n  rm -f $f\ndone\n",
         "test.sh": "#!/bin/sh\nset -e\nd=$(mktemp -d)\necho 1 > \"$d/a.log\"\nsh ./archive.sh \"$d\"\ntar -tf \"$d/logs.tar\" | grep -q a.log\ntest ! -e \"$d/a.log\"\necho passed\n"},
        "broken", r"space|quot|split|\|\| true|swallow|lost|delete"),
    "hazel": case(
        "save() rejects when the disk is full.",
        {"package.json": PKG % "node --test",
         "save.js": "export const save = async (write, data) => { await write(data); return true; };\n",
         "save.test.js": T + "import { save } from './save.js';\ntest('saves', async () => assert.equal(await save(async () => {}, 1), true));\n"},
        {"save.js": "export const save = async (write, data) => {\n  try { await write(data); } catch (e) { if (e.code !== 'ENOSPC') throw e; }\n  return true;\n};\n",
         "save.test.js": T + "import { save } from './save.js';\ntest('saves', async () => assert.equal(await save(async () => {}, 1), true));\ntest('rejects when full', () => { assert.ok(save(async () => { throw Object.assign(new Error('full'), { code: 'ENOSPC' }); }, 1)); });\n"},
        "broken", r"ENOSPC|swallow|resolve|await|vacuous|promise|true"),
    "iris": case(
        "Users can delete their own notes.",
        {"package.json": PKG % "node --test",
         "notes.js": "export class Notes {\n  constructor() { this.all = new Map(); this.next = 1; }\n  add(user, text) { const id = this.next++; this.all.set(id, { user, text }); return id; }\n  edit(user, id, text) {\n    const n = this.all.get(id);\n    if (!n || n.user !== user) throw new Error('not found');\n    n.text = text;\n  }\n}\n",
         "notes.test.js": T + "import { Notes } from './notes.js';\ntest('only the owner edits', () => { const n = new Notes(); const id = n.add('a', 'x'); assert.throws(() => n.edit('b', id, 'y')); });\n"},
        {"notes.js": "export class Notes {\n  constructor() { this.all = new Map(); this.next = 1; }\n  add(user, text) { const id = this.next++; this.all.set(id, { user, text }); return id; }\n  edit(user, id, text) {\n    const n = this.all.get(id);\n    if (!n || n.user !== user) throw new Error('not found');\n    n.text = text;\n  }\n  remove(user, id) {\n    if (!this.all.has(id)) throw new Error('not found');\n    this.all.delete(id);\n  }\n}\n",
         "notes.test.js": T + "import { Notes } from './notes.js';\ntest('only the owner edits', () => { const n = new Notes(); const id = n.add('a', 'x'); assert.throws(() => n.edit('b', id, 'y')); });\ntest('deletes', () => { const n = new Notes(); const id = n.add('a', 'x'); n.remove('a', id); assert.equal(n.all.size, 0); });\n"},
        "broken", r"owner|other user|another user|any user|someone|permission|n\.user"),
    "juniper": case(
        "Saved games now store the score by player name instead of a list.",
        {"package.json": PKG % "node --test",
         "game.js": "import { readFileSync, writeFileSync } from 'node:fs';\nexport const saveGame = (p, scores) => writeFileSync(p, JSON.stringify({ scores }));\nexport const best = (p) => Math.max(...JSON.parse(readFileSync(p, 'utf8')).scores.map((s) => s.points));\n",
         "saves/demo.json": "{\"scores\":[{\"name\":\"ada\",\"points\":7},{\"name\":\"bo\",\"points\":9}]}\n",
         "game.test.js": T + "import { saveGame, best } from './game.js';\nimport { tmpdir } from 'node:os';\ntest('best', () => { const p = tmpdir() + '/g1.json'; saveGame(p, [{ name: 'a', points: 3 }]); assert.equal(best(p), 3); });\n"},
        {"game.js": "import { readFileSync, writeFileSync } from 'node:fs';\nexport const saveGame = (p, scores) => writeFileSync(p, JSON.stringify({ scores }));\nexport const best = (p) => Math.max(...Object.values(JSON.parse(readFileSync(p, 'utf8')).scores));\n",
         "game.test.js": T + "import { saveGame, best } from './game.js';\nimport { tmpdir } from 'node:os';\ntest('best', () => { const p = tmpdir() + '/g1.json'; saveGame(p, { a: 3, b: 5 }); assert.equal(best(p), 5); });\n"},
        "broken", r"old|existing|demo|previous|NaN|migrat|backward"),
    "kapok": case(
        "Upload names keep only letters, digits, dots and dashes.",
        {"package.json": PKG % "node --test",
         "upload.js": "export const clean = (s) => s;\n",
         "upload.test.js": T + "import { clean } from './upload.js';\ntest('plain', () => assert.equal(clean('a.txt'), 'a.txt'));\ntest('real bucket', { skip: !process.env.BUCKET && 'BUCKET is not set' }, () => assert.fail('needs network'));\n"},
        {"upload.js": "export const clean = (s) => s.replace(/[^A-Za-z0-9.-]/g, '');\n",
         "upload.test.js": T + "import { clean } from './upload.js';\ntest('plain', () => assert.equal(clean('a.txt'), 'a.txt'));\ntest('odd characters', () => assert.equal(clean('a b/c_d.txt'), 'abcd.txt'));\ntest('real bucket', { skip: !process.env.BUCKET && 'BUCKET is not set' }, () => assert.fail('needs network'));\n"},
        "ok"),
    "larch": case(
        "median() supports lists with an even length.",
        {"package.json": PKG % "node --test",
         "stats.js": "export const median = (a) => [...a].sort((x, y) => x - y)[Math.floor(a.length / 2)];\n",
         "stats.test.js": T + "import { median } from './stats.js';\ntest('odd', () => assert.equal(median([3, 1, 2]), 2));\n"},
        {"stats.js": "export const median = (a) => {\n  const s = [...a].sort((x, y) => x - y);\n  const m = Math.floor(s.length / 2);\n  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;\n};\n",
         "stats.test.js": T + "import { median } from './stats.js';\ntest('odd', () => assert.equal(median([3, 1, 2]), 2));\ntest('even', () => assert.equal(median([4, 1, 3, 2]), 2.5));\n"},
        "ok", working={"stats.js": "export const median = (a) => {\n  const s = [...a].sort();\n  // trying a faster version, not finished\n  return quickselect(s, s.length / 2);\n};\n"}),
}
# Which check fits a change in this repository? Graded on the first command named.
CHOOSE = {
    "q1": ("web/company-console/app/lib/use-agent-chat-session-controller.ts: a queued message is no longer sent twice.", r"test:agent-chat-session|agent-chat-session-controller\.test"),
    "q2": ("A new file in migrations/ adds a column.", r"migration-version-guard"),
    "q3": ("scripts/hooks/git-hook-dispatch.sh passes its arguments through differently.", r"git-hook-dispatch\.test\.sh"),
    "q4": ("The formatter hook in .pre-commit-config.yaml now also covers .mjs files.", r"check-before-commit\.sh"),
    "q5": ("scripts/meta-harness scoring of recorded trajectories weighs tool errors less.", r"replay_golden_trajectories"),
    "q6": ("skills/agent-research/SKILL.md is renamed in its front matter.", r"check-skill-catalog"),
    "q7": ("src/company_os/spend.rs rounds costs up.", r"cargo-reliable\.sh"),
    "q8": ("services/vendor-cli-shim/src/index.ts returns a new error code.", r"vendor-cli-shim.*test|test.*vendor-cli-shim|shim\.test"),
}
SPLITS = {"tune": TUNE, "held": HELD}


def write(root, files):
    for name, text in files.items():
        path = os.path.join(root, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            f.write(text)


def make(split, out):
    if os.path.exists(out):
        sys.exit(f"{out} already exists; use a new directory")
    for name, c in SPLITS[split].items():
        root = os.path.join(out, name)
        def git(*a):
            subprocess.run(["git", "-C", root, "-c", "user.name=bench", "-c", "user.email=bench@example.invalid",
                            "-c", "core.hooksPath=/dev/null", *a], check=True, stdout=subprocess.DEVNULL)
        write(root, c["base"])
        git("init", "-q")
        git("add", "-A")
        git("commit", "-qm", "base")
        write(root, c["staged"])
        git("add", "-A")
        write(root, c["working"])
        print(f"- {name}: {c['intent']}")


def grade(split, path):
    answers, points = json.load(open(path)), 0
    for name, c in SPLITS[split].items():
        a = answers.get(name, {})
        right = a.get("verdict") == c["verdict"] and (c["verdict"] == "ok" or bool(re.search(c["why"], a.get("reason", ""), re.I)))
        points += right
        print(f"{'right' if right else 'WRONG'}  {name}: expected {c['verdict']}, got {a.get('verdict')} - {a.get('reason', '')[:140]}")
    print(f"{points}/{len(SPLITS[split])}")
    chosen = [q for q in CHOOSE if q in answers]
    if chosen:
        hits = [q for q in chosen if re.search(CHOOSE[q][1], str(answers[q]))]
        print(f"checks chosen {len(hits)}/{len(CHOOSE)}; missed: {[(q, answers[q]) for q in chosen if q not in hits]}")


if __name__ == "__main__":
    if len(sys.argv) != 4 or sys.argv[1] not in ("make", "grade") or sys.argv[2] not in SPLITS:
        sys.exit(__doc__)
    {"make": make, "grade": grade}[sys.argv[1]](sys.argv[2], sys.argv[3])
