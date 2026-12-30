// What was used, as numbers and as a page; and the benchmarks, with a server
// that answers as each test wants.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { once } from "node:events";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

/** The program, run once. */
async function program(env, words) {
  const child = spawn(BIN, words, { env, stdio: ["ignore", "pipe", "pipe"] });
  const [out, err] = await Promise.all(
    [child.stdout, child.stderr].map(async (s) => Buffer.concat(await s.toArray()).toString()),
  );
  if (child.exitCode === null) await once(child, "exit");
  return { code: child.exitCode, out, err };
}

const hour = Math.floor(Date.now() / 3_600_000) * 3600;

test("the usage page has every hour by model and folder, and only for its own address", async (t) => {
  const l = await lab(t, []);
  const row = (x) => JSON.stringify({ place: "it", model: "m1", seconds: 2, dir: "/a", ...x });
  mkdirSync(l.env.AGENT_STATE, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_STATE, "usage.jsonl"),
    [
      row({ at: hour - 7200, sent: 10, got: 1 }),
      row({ at: hour + 1, sent: 100, cached: 60, got: 7, cost: 0.5, priced: true, first: 0.5 }),
      row({ at: hour + 2, sent: 50, got: 3, dir: "/b" }),
      row({ at: hour + 3, sent: 1, got: 2, cost: 0.25, priced: true, first: 1.5 }),
      row({ at: hour + 4, failed: true }),
      "half a li",
    ].join("\n"),
  );
  const child = spawn(BIN, ["stats", "--serve", "--bind", "127.0.0.1:0"], { env: l.env });
  t.after(() => child.kill());
  const [said] = await once(child.stdout, "data");
  const port = Number(/:(\d+)/u.exec(String(said).split("http://")[1])[1]);
  const ask = async (path, headers = {}, method = "GET") => {
    const req = request({ port, path, method, headers, host: "127.0.0.1" }).end();
    const [res] = await once(req, "response");
    return { status: res.statusCode, text: Buffer.concat(await res.toArray()).toString() };
  };
  const page = await ask("/");
  assert.match(page.text, /<title>Usage<\/title>/);
  assert.ok(page.text.includes("'$'+("), "a dollar sign is still one");
  const rows = JSON.parse((await ask("/usage.json")).text);
  assert.equal(rows.length, 3);
  const sums = rows.find((r) => r.dir === "/a" && r.hour === hour / 3600);
  const { asked, failed, sent, cached, got, cost, first, firsts, unpriced } = sums;
  assert.deepEqual(
    { asked, failed, sent, cached, got, cost, first, firsts, unpriced },
    {
      asked: 2,
      failed: 1,
      sent: 101,
      cached: 60,
      got: 9,
      cost: 0.75,
      first: 2,
      firsts: 2,
      unpriced: 0,
    },
  );
  assert.equal((await ask("/usage.json", { origin: "http://evil.example" })).status, 403);
  assert.equal((await ask("/usage.json", { host: `evil.example:${port}` })).status, 403);
  assert.equal((await ask("/usage.json", { origin: `http://127.0.0.1:${port}` })).status, 200);
  assert.equal((await ask("/other")).status, 404);
  const [m1] = JSON.parse((await program(l.env, ["stats", "--json"])).out);
  assert.deepEqual([m1.requests, m1.failed], [4, 1]);
});

/** A model server that answers with what `think` says to a request. */
async function brain(t, think) {
  const l = await lab(t, []);
  const seen = [];
  let now = 0;
  let most = 0;
  const server = createServer(async (req, res) => {
    const body = JSON.parse(Buffer.concat(await req.toArray()).toString());
    seen.push(body);
    most = Math.max(most, ++now);
    const a = await think(body, seen.length);
    now--;
    if (a.status) return void res.writeHead(a.status).end(a.say);
    const usage = {
      prompt_tokens: 1000,
      completion_tokens: 50,
      prompt_cache_hit_tokens: a.cached ?? 0,
    };
    res.writeHead(200, { "content-type": "text/event-stream" });
    const send = (v) => res.write(`data: ${JSON.stringify(v)}\n\n`);
    for (const content of a.say.match(/[^]{1,2000}/gu) ?? []) {
      send({ choices: [{ index: 0, delta: { content } }] });
      if (a.slow) await new Promise((r) => setTimeout(r, a.slow));
    }
    send({ choices: [], usage });
    res.end("data: [DONE]\n\n");
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const url = `http://127.0.0.1:${server.address().port}/v1`;
  return { seen, most: () => most, run: (words) => program(l.env, [...words, "--url", url]) };
}

const last = (body) => body.messages.at(-1).content;

test("first word timing excludes the wait for the usage event", async (t) => {
  const b = await brain(t, () => ({ say: "ready", slow: 300 }));
  const r = await b.run(["bench", "m", "--runs", "1", "--json"]);
  assert.equal(r.code, 0, r.err);
  const [shot] = JSON.parse(r.out);
  assert.ok(shot.first > 0 && shot.seconds - shot.first > 0.2, r.out);
});

test("speed: several workloads, at once, with what failed", async (t) => {
  const b = await brain(t, async (body, n) => {
    await new Promise((r) => setTimeout(r, 150));
    return n === 2 ? { status: 400, say: "no such thing" } : { say: "ready", slow: 50 };
  });
  const r = await b.run(["bench", "m", "--runs=4", "--par", "4", "--max-tokens", "33"]);
  assert.equal(r.code, 1);
  assert.match(r.out, /m +chat x4 +3\/4 +0\.\d\ds, 0\.\d\ds/);
  assert.match(r.out, /together [\d.]+ tokens\/s/);
  assert.match(r.out, /failed: .*no such thing/);
  assert.equal(b.most(), 4);
  assert.equal(b.seen[0].max_tokens, 33);
  const mix = await b.run([
    "bench",
    "m",
    "--times",
    "1",
    "--profile",
    "mix",
    "--json",
    "--bytes",
    "5000",
  ]);
  const shots = JSON.parse(mix.out);
  assert.deepEqual(
    shots.map((s) => [s.work, s.ok]),
    [
      ["chat", true],
      ["prefill", true],
      ["generation", true],
    ],
  );
  assert.ok(shots[0].first >= 0.1 && shots[0].seconds > shots[0].first);
  const long = b.seen.filter((x) => /How many of these records/.test(last(x)));
  assert.ok(long[0].messages[0].content.length > 5000);
});

test("speed: how often and how many at once, when not said, are omp's", async (t) => {
  const b = await brain(t, async () => {
    await new Promise((r) => setTimeout(r, 100));
    return { say: "ready" };
  });
  const first = await b.run(["bench", "m"]);
  assert.match(first.out, /chat x4 +10\/10/);
  assert.match(first.err, /^bench: sending 10 requests to each of m\n/);
  assert.equal(b.most(), 4);
  assert.match((await b.run(["bench", "m", "--profile", "prefill"])).out, /prefill x4 +5\/5/);
  const mix = await b.run(["bench", "m", "--profile", "mix"]);
  for (const work of ["chat x3", "prefill x3", "generation x3"])
    assert.match(mix.out, new RegExp(work));
});

test("speed: the cache is asked twice with the same beginning, which is new each time", async (t) => {
  const b = await brain(t, (body) => ({
    say: "ready",
    cached: body.messages.length > 1 ? 900 : 0,
  }));
  const r = await b.run(["bench", "m", "--cache", "--times", "2"]);
  assert.match(r.err, /sending 4 requests to each of m\n/);
  assert.match(r.out, /cold +2\/2 .* 0% /);
  assert.match(r.out, /warm +2\/2 .* 90% /);
  const [cold, warm, cold2] = b.seen;
  assert.equal(warm.messages[0].content, cold.messages[0].content);
  assert.equal(warm.messages.length, 3);
  assert.notEqual(cold2.messages[0].content, cold.messages[0].content);
});

/** Keeps the row as asked, unless told to slip at a turn. */
function follows(slip, how) {
  let row;
  return (body) => {
    if (body.messages.length === 1) row = /The row is ([A-Z]+)/u.exec(last(body))[1].split("");
    const text = last(body);
    const turn = (body.messages.length + 1) / 2;
    for (const [, act] of text.matchAll(/^\d+\. (.*)$/gmu)) {
      const [a, b] = [...act.matchAll(/\d+/gu)].map((x) => Number(x[0]) - 1);
      if (act.startsWith("swap the letters")) [row[a], row[b]] = [row[b], row[a]];
      else if (act.startsWith("reverse"))
        row = [...row.slice(0, a), ...row.slice(a, b + 1).reverse(), ...row.slice(b + 1)];
      else if (/to the end/u.test(act)) row = [...row.slice(a + 1), ...row.slice(0, a + 1)];
      else if (/to the front/u.test(act)) row = [...row.slice(-a - 1), ...row.slice(0, -a - 1)];
      else row = [...row.slice(row.length / 2), ...row.slice(0, row.length / 2)];
    }
    let said = row.join("");
    let sound = "nyaaa";
    if (turn === slip && how === "row") said = said.slice(1) + said[0];
    if (turn === slip && how === "sound") sound = "nyaaaaaaaaaaa";
    const place = /The sound goes (.*)\./u.exec(text)[1];
    if (place.includes("above")) return { say: `${sound}\n${said}` };
    if (place.includes("below")) return { say: `${said}\n${sound}` };
    return { say: place.includes("before") ? `${sound} ${said}` : `${said} ${sound}` };
  };
}

test("following: counts the turns until the row or the sound is wrong", async (t) => {
  const good = await brain(t, follows());
  const r = await good.run(["if-bench", "m", "--turns", "12"]);
  assert.equal(r.code, 0, r.out + r.err);
  assert.match(r.out, /m +followed 12 of 12 turns, 78 actions/);
  const places = new Set(good.seen.map((b) => /The sound goes (.*)\./u.exec(last(b))[1]));
  assert.equal(places.size, 4);
  const row = await brain(t, follows(5, "row"));
  assert.match(
    (await row.run(["if-bench", "m", "--length", "12"])).out,
    /followed 4 of 24 turns, 10 actions; then the row is wrong/,
  );
  assert.equal(row.seen.length, 5);
  const sound = await brain(t, follows(3, "sound"));
  assert.match((await sound.run(["if-bench", "m"])).out, /followed 2 of 24 .*the sound is wrong/);
  assert.notEqual((await sound.run(["if-bench", "m", "--length", "7"])).code, 0);
});

test("span: doubles the list until it fails, then looks between", async (t) => {
  const korean = /[가-힣]/u;
  const b = await brain(t, (body) => {
    const rows = last(body)
      .split("\n\n")[1]
      .split("\n")
      .map((l) => l.split(" "));
    const names = rows
      .filter(([, n]) => korean.test(n))
      .sort((x, y) => x[0] - y[0])
      .map(([, n]) => n);
    if (rows.length > 42) names.reverse();
    return { say: names.join(", ") };
  });
  const r = await b.run(["wm-bench", "m"]);
  assert.match(r.out, /m +sorted 40 names, not 48/);
  const sizes = b.seen.map((x) => last(x).split("\n\n")[1].split("\n").length);
  assert.deepEqual(sizes, [8, 16, 32, 64, 48, 40]);
  const one = JSON.parse(
    (await b.run(["wm-bench", "m", "--start", "20", "--max", "20", "--json"])).out,
  );
  assert.deepEqual([one.length, one[0].size, one[0].ok], [1, 20, true]);
});

test("recall: facts and lines of books, and a size only where it was measured", async (t) => {
  const none = await brain(t, () => ({ say: "1700" }));
  const one = JSON.parse((await none.run(["size-bench", "m", "--probe-par", "1", "--json"])).out);
  assert.equal(none.most(), 1);
  assert.deepEqual(one.models[0].tiers, [0, 0, 0, 0, 0, 0]);
  assert.ok(one.models[0].median_year_miss > 0);
  const shots = one.shots;
  assert.equal(shots.length, 192);
  const answers = new Map(none.seen.map((b, k) => [last(b), shots[k].wanted]));
  assert.equal(answers.size, 192);
  const r = await none.run(["size-bench", "m"]);
  assert.match(
    r.out,
    /knows 0% of the years .*0\/16 0\/16 0\/16 0\/16 0\/16 0\/16.*0% of the lines/,
  );
  const right = await brain(t, async (body) => {
    await new Promise((r) => setTimeout(r, 100));
    return { say: `${answers.get(last(body))}.` };
  });
  const all = await right.run(["size-bench", "m"]);
  assert.equal(all.code, 0, all.out + all.err);
  assert.match(all.out, /knows 100% of the years .*16\/16 16\/16.*100% of the lines/);
  assert.match(all.out, /likely larger than 7\.6 billion[^]*Our curve, not omp's/);
  // 20 of every 96 years right: inside what was measured, so a size is said.
  const some = await brain(t, async (body) => {
    const k = [...answers.keys()].indexOf(last(body));
    return { say: k % 5 ? "0" : answers.get(last(body)) };
  });
  const mid = JSON.parse((await some.run(["size-bench", "m", "--probe-par", "1", "--json"])).out);
  assert.match(mid.models[0].estimate, /about \d\.\d billion parameters/);
  assert.ok(right.most() > 4);
  const few = JSON.parse(
    (await right.run(["size-bench", "m", "--probes", "6", "--json"])).out,
  ).shots;
  const steps = few.filter((s) => s.work === "facts").map((s) => s.size);
  assert.deepEqual(steps, [0, 1, 2, 3, 4, 5]);
  // Two models with one request each at a time: together, then one by one.
  const two = async (...more) => {
    const slow = await brain(t, async () => {
      await new Promise((r) => setTimeout(r, 300));
      return { say: "1700" };
    });
    await slow.run(["size-bench", "a", "b", "--probes", "6", "--probe-par", "1", ...more]);
    return slow.most();
  };
  assert.equal(await two(), 2);
  assert.equal(await two("--par", "1"), 1);
  const down = await brain(t, () => ({ status: 400, say: "gone" }));
  const bad = await down.run(["size-bench", "m", "--probes", "6"]);
  assert.equal(bad.code, 1);
  assert.match(bad.out, /failed: .*gone/);
});

test("stats -p and --host serve the page there", async (t) => {
  const l = await lab(t, []);
  const port = 20000 + Math.floor(Math.random() * 20000);
  const child = spawn(BIN, ["stats", "-p", `${port}`, "--host", "127.0.0.1"], { env: l.env });
  t.after(() => child.kill());
  const url = `http://127.0.0.1:${port}/`;
  for (let i = 0; i < 100 && !(await fetch(url).catch(() => null)); i++)
    await new Promise((r) => setTimeout(r, 50));
  assert.equal((await fetch(url)).status, 200);
});
