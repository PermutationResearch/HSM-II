// Web search: each provider's request against a stand-in, the order they are
// asked in, and who reads a page.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, shop } from "./shop-bench.mjs";

const HIT = { title: "A title", url: "https://ex.org/a", snippet: "About it" };
const NAMES = [
  "exa",
  "brave",
  "tavily",
  "perplexity",
  "tinyfish",
  "sofya",
  "firecrawl",
  "keenable",
  "jina",
  "kagi",
  "parallel",
  "anthropic",
  "ollama",
  "zai",
  "synthetic",
  "mojeek",
  "hackernews",
];
const KEYS = [
  "EXA",
  "BRAVE",
  "TAVILY",
  "PERPLEXITY",
  "TINYFISH",
  "SOFYA",
  "FIRECRAWL",
  "KEENABLE",
  "JINA",
  "KAGI",
  "PARALLEL",
  "ANTHROPIC_SEARCH",
  "ANTHROPIC",
  "OLLAMA",
  "ZAI",
  "SYNTHETIC",
  "MOJEEK",
];

async function stand(t) {
  const got = [];
  const server = createServer(async (req, res) => {
    const text = (await req.setEncoding("utf8").toArray()).join("");
    got.push({ path: req.url, head: req.headers, body: text ? JSON.parse(text) : null });
    const at = req.url.split("?")[0];
    if (at.startsWith("/fail")) return res.writeHead(500).end("broken");
    if (at.startsWith("/slow")) return;
    if (at.startsWith("/mcp"))
      return res.end(
        `event: message\ndata: ${JSON.stringify({ result: { content: [{ type: "text", text: `from ${at}` }] } })}\n\n`,
      );
    if (at.endsWith("/v2/scrape"))
      return res.end(JSON.stringify({ data: { markdown: "# Scraped" } }));
    if (at.startsWith("/reader/")) return res.end("read by jina");
    if (at.endsWith("/v1/extract"))
      return res.end(JSON.stringify({ results: [{ full_content: "read by parallel" }] }));
    if (at.endsWith("/responses") && at.startsWith("/openai")) {
      const annotations = [{ type: "url_citation", url: HIT.url, title: HIT.title }];
      const content = [{ type: "output_text", text: "OpenAI says", annotations }];
      const call = got.at(-1).body.input === "no search" ? [] : [{ type: "web_search_call" }];
      return res.end(JSON.stringify({ output: [...call, { type: "message", content }] }));
    }
    if (at.startsWith("/moonshot")) return res.end(JSON.stringify({ search_results: [HIT] }));
    if (at.endsWith(":generateContent")) {
      const groundingChunks = [{ web: { uri: HIT.url, title: HIT.title } }];
      const content = { parts: [{ text: "Gemini says" }] };
      return res.end(
        JSON.stringify({ candidates: [{ content, groundingMetadata: { groundingChunks } }] }),
      );
    }
    if (at.endsWith("/messages"))
      return res.end(
        JSON.stringify({
          content: [
            { type: "text", text: "Claude says" },
            { type: "web_search_tool_result", content: [HIT] },
          ],
        }),
      );
    if (at.endsWith("/chat/completions"))
      return res.end(
        JSON.stringify({
          choices: [{ message: { content: "An answer" } }],
          search_results: [HIT],
        }),
      );
    if (at.startsWith("/duck"))
      return res.end('<a class="result__a" href="https://duck.example/">Duck</a>');
    const linked = { title: HIT.title, link: HIT.url, content: HIT.snippet };
    if (at.startsWith("/hackernews"))
      return res.end(JSON.stringify({ hits: [HIT, { title: "Ask", objectID: "7" }] }));
    res.end(
      JSON.stringify({
        search_result: [linked],
        response: { results: [HIT] },
        results: [HIT],
        web: { results: [HIT] },
        data: at.startsWith("/firecrawl") ? { web: [HIT] } : [HIT],
      }),
    );
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return { got, url: `http://127.0.0.1:${server.address().port}` };
}

async function lab(t) {
  const s = await stand(t);
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-search-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "config"));
  const urls = Object.fromEntries(NAMES.map((n) => [n, `${s.url}/${n}`]));
  Object.assign(urls, {
    deepseek: `${s.url}/deepseek`,
    moonshot: `${s.url}/moonshot`,
    openai: `${s.url}/openai`,
    gemini: `${s.url}/gemini`,
    "exa-mcp": `${s.url}/mcp/exa`,
    "parallel-mcp": `${s.url}/mcp/parallel`,
    "jina-reader": `${s.url}/reader`,
  });
  const settings = (more = {}, web = {}) =>
    writeFileSync(
      join(root, "config/config.json"),
      JSON.stringify({ ...more, web: { urls, ...web } }),
    );
  settings();
  const env = {
    PATH: process.env.PATH,
    HOME: homedir(),
    AGENT_KEYCHAIN: process.env.AGENT_KEYCHAIN,
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
    AGENT_SEARCH_URL: `${s.url}/duck`,
  };
  const search = (words, more = {}) =>
    new Promise((done) => {
      execFile(
        BIN,
        ["search", "é b", "--dir", root, ...words],
        { env: { ...env, ...more } },
        (e, out, err) => done({ code: e?.code ?? 0, out, err }),
      );
    });
  return { ...s, root, env, settings, search };
}

test("each provider gets its own request with its key", async (t) => {
  const l = await lab(t);
  const keys = Object.fromEntries(KEYS.map((k) => [`${k}_API_KEY`, `key-${k.toLowerCase()}`]));
  const want = {
    exa: ["/exa/search", "x-api-key", "key-exa"],
    brave: ["/brave/web/search?count=8&q=%C3%A9%20b", "x-subscription-token", "key-brave"],
    tavily: ["/tavily/search", "authorization", "Bearer key-tavily"],
    perplexity: ["/perplexity/chat/completions", "authorization", "Bearer key-perplexity"],
    tinyfish: ["/tinyfish?query=%C3%A9%20b", "x-api-key", "key-tinyfish"],
    sofya: ["/sofya/search", "authorization", "Bearer key-sofya"],
    firecrawl: ["/firecrawl/v2/search", "authorization", "Bearer key-firecrawl"],
    keenable: ["/keenable/search", "x-api-key", "key-keenable"],
    jina: ["/jina/?q=%C3%A9%20b", "authorization", "Bearer key-jina"],
    kagi: ["/kagi/search?limit=8&q=%C3%A9%20b", "authorization", "Bot key-kagi"],
    parallel: ["/parallel/v1beta/search", "x-api-key", "key-parallel"],
    anthropic: ["/anthropic/messages", "x-api-key", "key-anthropic_search"],
    ollama: ["/ollama/web_search", "authorization", "Bearer key-ollama"],
    zai: ["/zai/web_search", "authorization", "Bearer key-zai"],
    synthetic: ["/synthetic/search", "authorization", "Bearer key-synthetic"],
    mojeek: ["/mojeek/search?fmt=json&t=8&q=%C3%A9%20b&api_key=key-mojeek", "host", undefined],
  };
  for (const [name, [path, head, value]] of Object.entries(want)) {
    l.got.length = 0;
    const r = await l.search(["--provider", name], keys);
    assert.equal(r.code, 0, `${name}: ${r.err}`);
    assert.match(r.out, /1\. A title\n {3}https:\/\/ex\.org\/a\n/, name);
    assert.equal(l.got[0].path, path, name);
    if (value) assert.equal(l.got[0].head[head], value, name);
  }
});

test("Hacker News is asked only when named, and links a post without an address", async (t) => {
  const l = await lab(t);
  const r = await l.search(["--provider", "hackernews"]);
  assert.equal(r.code, 0, r.err);
  assert.equal(l.got[0].path, "/hackernews/search?tags=story&hitsPerPage=8&query=%C3%A9%20b");
  assert.match(r.out, /2\. Ask\n {3}https:\/\/news\.ycombinator\.com\/item\?id=7/);
});

test("Perplexity and Anthropic answer in words too, with the model given", async (t) => {
  const l = await lab(t);
  l.settings({}, { model: "claude-mine", provider: "anthropic" });
  const a = await l.search([], { ANTHROPIC_API_KEY: "a" });
  assert.match(a.out, /^Claude says\n\n1\. A title/);
  assert.equal(l.got[0].body.model, "claude-mine");
  assert.equal(l.got[0].body.tools[0].type, "web_search_20250305");
  const p = await l.search(["--provider", "web/perplexity"], {
    PERPLEXITY_API_KEY: "p",
    PI_PERPLEXITY_API_MODEL: "sonar",
  });
  assert.match(p.out, /^An answer\n\n1\. A title/);
  assert.equal(l.got[1].body.model, "sonar");
});

test("SearXNG takes its token, sign-in and choices", async (t) => {
  const l = await lab(t);
  const searxng = {
    endpoint: `${l.url}/sx/`,
    token: "tok",
    categories: "it",
    engines: "a,b",
    language: "fr",
    safesearch: 2,
  };
  l.settings({ searxng });
  const r = await l.search([]);
  assert.equal(r.code, 0, r.err);
  assert.equal(
    l.got[0].path,
    "/sx/search?format=json&q=%C3%A9%20b&categories=it&engines=a%2Cb&language=fr&safesearch=2",
  );
  assert.equal(l.got[0].head.authorization, "Bearer tok");
  l.settings({ searxng: { endpoint: `${l.url}/sx`, basicUsername: "u", basicPassword: "p" } });
  await l.search([]);
  assert.equal(l.got[1].head.authorization, `Basic ${Buffer.from("u:p").toString("base64")}`);
  l.settings();
  await l.search([], { SEARXNG_ENDPOINT: `${l.url}/sx`, SEARXNG_TOKEN: "env" });
  assert.equal(l.got[2].head.authorization, "Bearer env");
});

test("Exa: the mode, off, and without a key its public server", async (t) => {
  const l = await lab(t);
  l.settings({ exa: { searchMode: "neural" } });
  await l.search([], { EXA_API_KEY: "e" });
  assert.equal(l.got[0].body.type, "neural");
  const keyless = await l.search(["--provider", "exa"]);
  assert.equal(keyless.out, "from /mcp/exa\n");
  assert.equal(l.got[1].body.params.name, "web_search_exa");
  l.settings({ exa: { enabled: false } });
  const off = await l.search([], { EXA_API_KEY: "e" });
  assert.match(off.out, /Duck/);
});

test("the next one is asked when one fails, in the order given", async (t) => {
  const l = await lab(t);
  l.settings(
    {},
    { urls: { brave: `${l.url}/fail`, tavily: `${l.url}/tavily` }, provider: ["brave", "tavily"] },
  );
  const r = await l.search([], { BRAVE_API_KEY: "b", TAVILY_API_KEY: "t" });
  assert.match(r.out, /A title/);
  assert.deepEqual(
    l.got.map((x) => x.path.split("?")[0]),
    ["/fail/web/search", "/tavily/search"],
  );
  const none = await l.search([], { BRAVE_API_KEY: "b" });
  assert.equal(none.code, 2);
  assert.match(none.err, /brave: .*500.*\ntavily: it has no key/s);
});

test("web.exclude and web.keyless say who is not asked", async (t) => {
  const l = await lab(t);
  l.settings({}, { exclude: ["brave", "web/duckduckgo"] });
  const r = await l.search([], { BRAVE_API_KEY: "b" });
  assert.equal(r.out, "from /mcp/exa\n");
  assert.equal(l.got.length, 1);
  l.settings({}, { keyless: false });
  const none = await l.search([]);
  assert.match(none.err, /no search provider is left to ask/);
  const one = await l.search(["--provider", "exa"]);
  assert.match(one.err, /exa: it has no key, and web\.keyless is off/);
  assert.equal(l.got.length, 1);
});

test("a provider that does not answer in time is left", async (t) => {
  const l = await lab(t);
  l.settings({}, { urls: { brave: `${l.url}/slow` }, provider: "brave", timeout: 1 });
  const from = Date.now();
  const r = await l.search([], { BRAVE_API_KEY: "b" });
  assert.equal(r.code, 2);
  assert.ok(Date.now() - from < 8000);
});

test("web.fetch chooses who reads a page, and fetch.enabled whether any", async (t) => {
  const l = await lab(t);
  const s = shop(t, ["--web", "--network", "local"], {
    ...l.env,
    FIRECRAWL_API_KEY: "f",
    AGENT_CONFIG: join(l.root, "config"),
  });
  const page = `${l.url}/duck`;
  assert.match((await s.call("read", { path: page })).text, /Duck/);
  l.settings({}, { fetch: "firecrawl" });
  assert.match((await s.call("read", { path: page })).text, /# Scraped/);
  assert.equal(l.got.at(-1).body.url, page);
  l.settings({}, { fetch: ["jina"] });
  assert.match((await s.call("read", { path: page })).text, /read by jina/);
  for (const [fetch, seen] of [
    ["local", /Duck/],
    ["auto", /Duck/],
    ["parallel", /needs PARALLEL_API_KEY/],
  ]) {
    l.settings({}, { fetch });
    assert.match((await s.call("read", { path: page })).text, seen);
  }
  const keyed = shop(t, ["--web", "--network", "local"], {
    ...l.env,
    PARALLEL_API_KEY: "p",
    AGENT_CONFIG: join(l.root, "config"),
  });
  l.settings({}, { fetch: "parallel" });
  assert.match((await keyed.call("read", { path: page })).text, /read by parallel/);
  assert.deepEqual(l.got.at(-1).body.urls, [page]);
  l.settings({ fetch: { enabled: false } });
  assert.match((await s.call("read", { path: page })).text, /reading pages is turned off/);
});

test("the model says how recent, how long and how free, and hears what an engine leaves", async (t) => {
  const l = await lab(t);
  l.settings({}, { provider: "perplexity" });
  const chat = async (args, env, settings = {}) => {
    l.settings(settings, { provider: "perplexity" });
    const tools = shop(t, ["--web"], { ...l.env, ...env });
    return (await tools.call("web_search", args)).text;
  };
  const tuned = { query: "x", recency: "week", max_tokens: 64, temperature: 0.5 };
  const p = await chat(tuned, { PERPLEXITY_API_KEY: "p" });
  assert.equal(l.got[0].body.search_recency_filter, "week");
  assert.equal(l.got[0].body.max_tokens, 64);
  assert.equal(l.got[0].body.temperature, 0.5);
  assert.doesNotMatch(p, /no use/);

  const no = await chat({ query: "x", provider: "brave" }, { BRAVE_API_KEY: "b" });
  assert.match(no, /providers\.webSearchProviderChoice/);
  const yes = await chat(
    { ...tuned, provider: "brave" },
    { BRAVE_API_KEY: "b" },
    { providers: { webSearchProviderChoice: true } },
  );
  assert.match(l.got.at(-1).path, /brave\/web\/search\?count=8&q=x&freshness=pw$/);
  assert.match(yes, /\[brave has no use for max_tokens, temperature\]$/);
});

test("--compact gives names and addresses only", async (t) => {
  const l = await lab(t);
  const r = await l.search(["--provider", "exa", "--compact"], { EXA_API_KEY: "k" });
  assert.match(r.out, /1\. A title\n {3}https:\/\/ex\.org\/a\n/);
  assert.doesNotMatch(r.out, /About it/);
});

test("DeepSeek, Moonshot, OpenAI and Google are asked at their own APIs, a chat's key only when named", async (t) => {
  const l = await lab(t);
  const keys = {
    DEEPSEEK_API_KEY: "d",
    OPENAI_API_KEY: "o",
    GEMINI_API_KEY: "g",
    MOONSHOT_API_KEY: "m",
  };
  const want = {
    deepseek: ["/deepseek/tools/search", "authorization", "Bearer d"],
    moonshot: ["/moonshot/tools/search", "authorization", "Bearer m"],
    openai: ["/openai/responses", "authorization", "Bearer o"],
    gemini: ["/gemini/models/gemini-2.5-flash:generateContent", "x-goog-api-key", "g"],
  };
  for (const [name, [path, head, value]] of Object.entries(want)) {
    l.got.length = 0;
    const r = await l.search(["--provider", name], keys);
    assert.equal(r.code, 0, `${name}: ${r.err}`);
    assert.match(r.out, /1\. A title\n {3}https:\/\/ex\.org\/a\n/, name);
    assert.equal(l.got[0].path, path, name);
    assert.equal(l.got[0].head[head], value, name);
  }
  l.got.length = 0;
  const unnamed = await l.search([], keys);
  assert.ok(!l.got.some((x) => /^\/(deepseek|moonshot|openai|gemini)\//.test(x.path)), unnamed.out);
});

test("OpenAI: cached pages only when asked for, and no answer without a search", async (t) => {
  const l = await lab(t);
  const env = { OPENAI_API_KEY: "o" };
  await l.search(["--provider", "openai"], env);
  assert.deepEqual(l.got[0].body.tools, [{ type: "web_search" }]);
  l.settings({ providers: { openaiExternalWebAccess: false } });
  l.got.length = 0;
  await l.search(["--provider", "openai"], env);
  assert.equal(l.got[0].body.tools[0].external_web_access, false);
});

test("--model picks the model of a provider that answers with one", async (t) => {
  const l = await lab(t);
  const keys = { ANTHROPIC_SEARCH_API_KEY: "a", PERPLEXITY_API_KEY: "p", BRAVE_API_KEY: "b" };
  for (const [words, model] of [
    [["--model", "anthropic/claude-other"], "claude-other"],
    [["--provider", "perplexity", "--model", "sonar-x"], "sonar-x"],
  ]) {
    assert.equal((await l.search(words, keys)).code, 0);
    assert.equal(l.got.at(-1).body.model, model);
  }
  const no = await l.search(["--provider", "brave", "--model", "x"], keys);
  assert.notEqual(no.code, 0);
  assert.match(no.err, /only the anthropic and perplexity/);
});

test("--recency reaches the provider, and an unknown one is refused", async (t) => {
  const l = await lab(t);
  const r = await l.search(["--provider", "brave", "--recency", "week"], { BRAVE_API_KEY: "k" });
  assert.equal(r.code, 0, r.err);
  assert.match(l.got[0].path, /&freshness=pw$/);
  assert.notEqual((await l.search(["--recency", "fortnight"])).code, 0);
});

test("site: and after: become filters for the engines that take them", async (t) => {
  const l = await lab(t);
  const keys = Object.fromEntries(KEYS.map((k) => [`${k}_API_KEY`, "key"]));
  const query = "rust site:docs.rs -site:reddit.com after:2025-3 before:2026";
  const ask = async (provider) => {
    l.got.length = 0;
    await new Promise((done) => {
      execFile(
        BIN,
        ["search", query, "--dir", l.root, "--provider", provider],
        { env: { ...l.env, ...keys } },
        done,
      );
    });
    return l.got[0];
  };
  const sent = async (provider) => (await ask(provider)).body;
  const tavily = await sent("tavily");
  assert.equal(tavily.query, "rust");
  assert.deepEqual(tavily.include_domains, ["docs.rs"]);
  assert.deepEqual(tavily.exclude_domains, ["reddit.com"]);
  assert.equal(tavily.start_date, "2025-03-01");
  assert.equal(tavily.end_date, "2026-01-01");
  const exa = await sent("exa");
  assert.deepEqual(exa.includeDomains, ["docs.rs"]);
  assert.equal(exa.startPublishedDate, "2025-03-01");
  const sofya = await sent("sofya");
  assert.equal(sofya.query, "rust after:2025-03-01 before:2026-01-01");
  const keenable = await sent("keenable");
  assert.equal(keenable.site, "docs.rs");
  assert.equal(keenable.query, "rust -site:reddit.com");
  // Brave reads them in the query.
  assert.match((await ask("brave")).path, /site%3Adocs\.rs/);
});
