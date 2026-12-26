import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const script = readFileSync(new URL("./page/page.js", import.meta.url), "utf8");
const terminal = script.slice(script.indexOf("const ANSI ="), script.indexOf("const KEYS ="));
const TerminalScreen = runInNewContext(terminal + "\nTerminalScreen", {
  document: {
    createDocumentFragment: () => ({
      children: [],
      append(node) {
        this.children.push(node);
      },
    }),
  },
  h: (tag, attrs, text) => ({ tag, text, style: {} }),
});

const row = (term, y) => Array.from(term.grid[y], (cell) => cell?.ch ?? " ").join("");

test("the browser script fits the built-in asset buffer", () => {
  assert.ok(Buffer.byteLength(script) <= 65536);
  new Function(script);
});

test("colours and attributes survive streamed escape sequences and reset independently", () => {
  const term = new TerminalScreen({ rows: 3, cols: 15 });
  term.write("\x1b[3");
  term.write("1;1mRED\x1b[0m!\x1b[38;5;196;48;2;1;2;3mX");
  assert.equal(row(term, 0), "RED!X");
  const cells = term.grid[0];
  assert.equal(cells[0].pen.bold, true);
  assert.equal(cells[2].pen.fg, "#ef6c71");
  assert.equal(cells[3].pen.fg, undefined);
  assert.equal(cells[4].pen.fg, "rgb(255,0,0)");
  assert.equal(cells[4].pen.bg, "rgb(1,2,3)");
});

test("progress updates overwrite lines and addressing, deletion and clearing affect the grid", () => {
  const term = new TerminalScreen({ rows: 3, cols: 15 });
  term.write("download 90%\rdone\x1b[K");
  assert.equal(row(term, 0), "done");
  term.write("\x1b[2;3Haxc\x1b[2D\x1b[P");
  assert.equal(row(term, 1), "  ac");
  term.write("\x1b[2J\x1b[Hok");
  assert.equal(row(term, 0), "ok");
  assert.equal(row(term, 1), "");
});

test("alternate screen, input modes, resizing and scrollback", () => {
  const term = new TerminalScreen({ rows: 4, cols: 12 });
  term.write("one\r\ntwo\r\nthree\r\nshell");
  term.write("\x1b[?1049h\x1b[?1;2004h\x1b[?25lapp");
  assert.equal(row(term, 0), "app");
  assert.ok(term.bracketed && term.application && !term.cursor);
  term.resize({ rows: 2, cols: 10 });
  term.write("\x1b[?1;2004l\x1b[?25h\x1b[?1049l");
  assert.ok(!term.bracketed && !term.application && term.cursor);
  assert.equal(row(term, 0), "three");
  assert.equal(row(term, 1), "shell");
  assert.equal(term.history.length, 2);
  term.write("\r\nline".repeat(1010));
  assert.equal(term.history.length, 1000);
});

test("titles and clipboard escapes are discarded and markup stays text", () => {
  const term = new TerminalScreen({ rows: 2, cols: 20 });
  term.write("\x1b]0;title\x07\x1b]52;c;payload\x1b");
  term.write("\\<mark>");
  let nodes;
  term.render({
    replaceChildren(fragment) {
      nodes = fragment.children;
    },
  });
  assert.equal(nodes[0].tag, "span");
  assert.equal(nodes[0].text, "<mark>");
  assert.equal(nodes[1].className, "caret");
});

test("reverse index above a scrolling region cannot leave the screen", () => {
  const term = new TerminalScreen({ rows: 4, cols: 12 });
  term.write("\x1b[2;4r\x1bMtop");
  assert.equal(row(term, 0), "top");
});
