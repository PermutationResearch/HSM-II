// Where `N*` of a hashline edit says a block begins and ends, in the cases that
// brackets and indentation alone get wrong. The ranges are those of tree-sitter
// (`measure/blocks.py` compares the two over real files).
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { lab } from "./chat-bench.mjs";

const TICK = "`";
// The name of the file, its lines, then the block as [first line, last line];
// a last line of 0 means the line is refused.
const CASES = [
  [
    "a.rs",
    [
      "/// Says what f does.",
      '#[cfg(feature = "x")]',
      "fn f<'a>(s: &'a str) -> &'a str {",
      '    let t = r#"}',
      '"#;',
      "    s",
      "}",
    ],
    [1, 7],
  ],
  ["a.rs", ['const A: &str = "{";', "const B: u8 = 1;"], [1, 0]],
  [
    "a.py",
    [
      "@cache",
      "def f(",
      "    x,",
      ") -> int:",
      '    s = """',
      "not code }",
      '"""',
      "    if x:",
      "        return 1",
      "    else:",
      "        return 2",
    ],
    [1, 11],
  ],
  ["a.py", ["if x:", "    pass", "elif y:", "    pass", "z = 1"], [1, 4]],
  [
    "a.js",
    [
      "function f(a) {",
      `  const s = ${TICK}\${a ? "}" : "{"}`,
      `{${TICK};`,
      "  return /}/.test(s);",
      "}",
    ],
    [1, 5],
  ],
  ["a.tsx", ["const x = (", "  <ul>", "    <li>don't</li>", "  </ul>", ");"], [2, 4]],
  [
    "a.c",
    ["static int", "add(int a, int b)", "{", '    puts("}"); // }', "    return a + b;", "}"],
    [1, 6],
  ],
  ["a.cs", ["[Test]", "public void A()", "{", "}"], [1, 4]],
  [
    "a.rb",
    ["def f", "  s = <<~END", "    end", "  END", "  %r!}!", "rescue Error", "  nil", "end"],
    [1, 8],
  ],
  ["a.sh", ["f() {", "  cat <<EOF", "}", "EOF", '  echo "${x#}"', "}"], [1, 6]],
  ["a.lua", ["local t = {", "  [[", "}", "]], -- }", "}"], [1, 5]],
  ["a.yaml", ["jobs:", "  - name: it's", "    run: x", "# }", "other: 1"], [1, 3]],
  [
    "a.ex",
    [
      "defp f(t) do",
      "  x =",
      "    case Regex.run(~r/<?((a)\\s*)#{t}/m, t) do",
      "      _ -> 1",
      "    end",
      "",
      "  {x, 2}",
      "end",
    ],
    [2, 5],
  ],
  ["a.m", ["@implementation A", "", "- (void)f {", "}", "", "@end", "int x;"], [1, 6]],
  [
    "a.sql",
    [
      "CREATE FUNCTION f()",
      "RETURNS int AS $$",
      "BEGIN",
      "  IF x THEN",
      "    RETURN 1;",
      "  END IF;",
      "END;",
      "$$ LANGUAGE plpgsql;",
      "SELECT 1;",
    ],
    [1, 8],
  ],
];

test("a block reaches where the syntax tree has it end", async (t) => {
  for (const [name, lines, [first, last]] of CASES) {
    const text = `${lines.join("\n")}\n`;
    const tag = createHash("sha256").update(text).digest("hex").slice(0, 4).toUpperCase();
    const calls = [
      ["read", { path: name }],
      ["edit", { input: `*** Begin Patch\n[${name}#${tag}]\nCUT ${first}*\n*** End Patch` }],
    ];
    const l = await lab(t, [...calls.map((c) => ({ calls: [c] })), { say: "done" }]);
    mkdirSync(join(l.root, "config"), { recursive: true });
    writeFileSync(
      join(l.root, "config", "config.json"),
      JSON.stringify({ edit: { mode: "hashline" } }),
    );
    writeFileSync(join(l.src, name), text);
    await l.pipe("go\n");
    const said = l.asked
      .at(-1)
      .body.messages.filter((m) => m.role === "tool")
      .map((m) => m.content);
    if (!last) {
      assert.match(said[1], new RegExp(`line ${first} is a block of one line`), name);
      continue;
    }
    const kept = [...lines.slice(0, first - 1), ...lines.slice(last)];
    assert.equal(
      readFileSync(join(l.src, name), "utf8"),
      kept.map((x) => `${x}\n`).join(""),
      `${name}: ${said[1]}`,
    );
  }
});
