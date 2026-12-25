// The providers we know by name: their addresses, their keys, and the request
// each kind sends to a stand-in.
import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as secureServer } from "node:https";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BIN } from "./chat-bench.mjs";

const ANSWERS = {
  "/chat/completions": { choices: [{ message: { role: "assistant", content: "hi" } }] },
  "/messages": { content: [{ type: "text", text: "hi" }], stop_reason: "end_turn" },
  "/responses": {
    status: "completed",
    output: [{ type: "message", content: [{ type: "output_text", text: "hi" }] }],
  },
};

/** A folder with its own settings, and no key of anyone's in the environment. */
function home(t) {
  const root = realpathSync(mkdtempSync(join(homedir(), ".agent-makers-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const d of ["src", "config"]) mkdirSync(join(root, d));
  execFileSync("git", ["init", "-q"], { cwd: join(root, "src") });
  const env = {
    PATH: process.env.PATH,
    HOME: homedir(),
    AGENT_KEYCHAIN: process.env.AGENT_KEYCHAIN,
    AGENT_CONFIG: join(root, "config"),
    AGENT_STATE: join(root, "state"),
    CODE_INDEX_DB: join(root, "i.sqlite"),
  };
  const settings = (v) => writeFileSync(join(root, "config/config.json"), JSON.stringify(v));
  const run = (words, more = {}) =>
    new Promise((done) => {
      execFile(BIN, words, { env: { ...env, ...more }, cwd: join(root, "src") }, (e, out, err) =>
        done({ code: e?.code ?? 0, out, err }),
      );
    });
  const ask = (model, more) =>
    run(["ask", "q", "--dir", join(root, "src"), "--engine", "local", "--model", model], more);
  return { root, settings, run, ask };
}

async function stand(t, tls) {
  const got = [];
  const handle = async (req, res) => {
    const body = JSON.parse((await req.setEncoding("utf8").toArray()).join("") || "null");
    got.push({ path: req.url, head: req.headers, body });
    const end = Object.keys(ANSWERS).find((k) => req.url.split("?")[0].endsWith(k));
    if (!end) return res.writeHead(404).end("no");
    res.end(JSON.stringify(ANSWERS[end]));
  };
  const server = (tls ? secureServer(tls, handle) : createServer(handle)).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return { got, url: `${tls ? "https" : "http"}://127.0.0.1:${server.address().port}` };
}

const KNOWN = `
anthropic api.anthropic.com ANTHROPIC_API_KEY
openai api.openai.com OPENAI_API_KEY
google generativelanguage.googleapis.com GEMINI_API_KEY
groq api.groq.com GROQ_API_KEY
cerebras api.cerebras.ai CEREBRAS_API_KEY
xai api.x.ai XAI_API_KEY
xai-oauth api.x.ai XAI_OAUTH_TOKEN
openrouter openrouter.ai OPENROUTER_API_KEY
kilo api.kilo.ai KILO_API_KEY
mistral api.mistral.ai MISTRAL_API_KEY
zai api.z.ai ZAI_API_KEY
zhipu-coding-plan open.bigmodel.cn ZHIPU_API_KEY
umans api.code.umans.ai UMANS_AI_CODING_PLAN_API_KEY
abliteration api.abliteration.ai ABLITERATION_API_KEY
minimax api.minimax.io MINIMAX_API_KEY
minimax-cn api.minimaxi.com MINIMAX_CN_API_KEY
minimax-code api.minimax.io MINIMAX_CODE_API_KEY
minimax-code-cn api.minimaxi.com MINIMAX_CODE_CN_API_KEY
opencode-zen opencode.ai OPENCODE_API_KEY
opencode-go opencode.ai OPENCODE_API_KEY
cline-pass api.cline.bot CLINE_API_KEY
commandcode api.commandcode.ai COMMAND_CODE_API_KEY
charm-hyper hyper.charm.land CHARM_HYPER_API_KEY
vercel-ai-gateway ai-gateway.vercel.sh AI_GATEWAY_API_KEY
stepfun api.stepfun.com STEPFUN_API_KEY
singularityapi-dev api.singularityapi.dev SINGULARITYAPI_DEV_API_KEY
singularityapi-tech api.singularityapi.tech SINGULARITYAPI_TECH_API_KEY
scaleway api.scaleway.ai SCW_SECRET_KEY
otari api.otari.ai OTARI_API_KEY
verda inference.verda.com VERDA_INFERENCE_API_KEY
sarvam api.sarvam.ai SARVAM_API_KEY
aiand api.aiand.com AIAND_API_KEY
aimlapi api.aimlapi.com AIMLAPI_API_KEY
alibaba-coding-plan coding-intl.dashscope.aliyuncs.com ALIBABA_CODING_PLAN_API_KEY
alibaba-token-plan token-plan.maas.qwencloudapi.com ALIBABA_TOKEN_PLAN_API_KEY
baseten inference.baseten.co BASETEN_API_KEY
chutes llm.chutes.ai CHUTES_API_KEY
coralbricks inference.coralbricks.ai CORAL_API_KEY
coralbricks-subscription inference.coralbricks.ai CORAL_SUBSCRIPTION_KEY
coreweave api.inference.wandb.ai COREWEAVE_API_KEY
deepinfra api.deepinfra.com DEEPINFRA_API_KEY
deepseek api.deepseek.com DEEPSEEK_API_KEY
siliconflow api.siliconflow.com SILICONFLOW_API_KEY
siliconflow-cn api.siliconflow.cn SILICONFLOW_CN_API_KEY
fireworks api.fireworks.ai FIREWORKS_API_KEY
firepass api.fireworks.ai FIREPASS_API_KEY
together api.together.xyz TOGETHER_API_KEY
modular api.modular.com MODULAR_API_KEY
nvidia integrate.api.nvidia.com NVIDIA_API_KEY
gmi-cloud api.gmi-serving.com GMI_API_KEY
huggingface router.huggingface.co HUGGINGFACE_HUB_TOKEN
inception api.inceptionlabs.ai INCEPTION_API_KEY
moonshot api.moonshot.ai MOONSHOT_API_KEY
kimi-code api.kimi.com KIMI_API_KEY
kimi-code-global api.kimi.ai KIMI_CODE_GLOBAL_API_KEY
meta api.meta.ai MODEL_API_KEY
nanogpt nano-gpt.com NANO_GPT_API_KEY
neuralwatt api.neuralwatt.com NEURALWATT_API_KEY
novita api.novita.ai NOVITA_API_KEY
venice api.venice.ai VENICE_API_KEY
zenmux zenmux.ai ZENMUX_API_KEY
modal inference.us-west.modal.direct MODAL_PROXY_TOKEN
qianfan qianfan.baidubce.com QIANFAN_API_KEY
qwen-portal portal.qwen.ai QWEN_OAUTH_TOKEN
refuseless api.refuseless.com REFUSELESS_API_KEY
synthetic api.synthetic.new SYNTHETIC_API_KEY
sakana api.sakana.ai SAKANA_API_KEY
sambanova api.sambanova.ai SAMBANOVA_API_KEY
xiaomi api.xiaomimimo.com XIAOMI_API_KEY
xiaomi-token-plan-ams token-plan-ams.xiaomimimo.com XIAOMI_TOKEN_PLAN_AMS_API_KEY
xiaomi-token-plan-cn token-plan-cn.xiaomimimo.com XIAOMI_TOKEN_PLAN_CN_API_KEY
xiaomi-token-plan-sgp token-plan-sgp.xiaomimimo.com XIAOMI_TOKEN_PLAN_SGP_API_KEY
ollama-cloud ollama.com OLLAMA_CLOUD_API_KEY
stencil cloud.stencil.so STENCIL_API_KEY
subq api.subq.ai SUBQ_API_KEY
`;

test("every provider with a key has its address and its variable", async (t) => {
  const h = home(t);
  const wrong = [];
  for (const line of KNOWN.trim().split("\n")) {
    const [name, host, variable] = line.split(" ");
    const r = await h.ask(`${name}/x`);
    if (!r.err.includes(`no key for ${host}.`) || !r.err.includes(`or set ${variable}`))
      wrong.push(`${name}: ${r.err.trim()}`);
  }
  assert.deepEqual(wrong, []);
});

test("one that needs more to have an address says what", async (t) => {
  const h = home(t);
  for (const [name, needs] of [
    ["azure", "AZURE_OPENAI_RESOURCE_NAME or AZURE_OPENAI_BASE_URL"],
    ["cloudflare-ai-gateway", "CLOUDFLARE_ACCOUNT_ID and CLOUDFLARE_GATEWAY_ID"],
    ["cloudflare-workers-ai", "CLOUDFLARE_ACCOUNT_ID"],
    ["snowflake", "SNOWFLAKE_ACCOUNT"],
    ["helmcode", "HELMCODE_BASE_URL"],
    ["arkanecloud", "ARKANECLOUD_BASE_URL"],
    ["yolo-auto", "YOLO_AUTO_BASE_URL"],
    ["wafer-serverless", "WAFER_SERVERLESS_BASE_URL"],
  ]) {
    const r = await h.ask(`${name}/x`);
    assert.match(r.err, new RegExp(`set ${needs} to use ${name}`), r.err);
  }
  const r = await h.ask("azure/x", { AZURE_OPENAI_RESOURCE_NAME: "acme" });
  assert.match(r.err, /no key for acme\.openai\.azure\.com/);
  const s = await h.ask("snowflake/x", { SNOWFLAKE_ACCOUNT: "org-acct" });
  assert.match(s.err, /no key for org-acct\.snowflakecomputing\.com/);
});

test("a chat provider gets the bearer key, also from the second variable", async (t) => {
  const h = home(t);
  const s = await stand(t);
  h.settings({ providers: { scaleway: { url: `${s.url}/v1` }, "llama.cpp": { url: s.url } } });
  const r = await h.ask("scaleway/qwen", { SCW_API_KEY: "second" });
  assert.equal(r.code, 0, r.err);
  assert.equal(s.got[0].path, "/v1/chat/completions");
  assert.equal(s.got[0].head.authorization, "Bearer second");
  assert.equal(s.got[0].body.model, "qwen");
  await h.ask("llamacpp/q", { LLAMA_CPP_API_KEY: "mine" });
  assert.equal(s.got[1].head.authorization, "Bearer mine");
});

test("one that speaks Claude's way gets no preview additions", async (t) => {
  const h = home(t);
  const s = await stand(t);
  h.settings({ providers: { minimax: { url: `${s.url}/anthropic/v1` } } });
  const r = await h.ask("minimax/m", { MINIMAX_API_KEY: "k" });
  assert.equal(r.code, 0, r.err);
  assert.equal(s.got[0].path, "/anthropic/v1/messages");
  assert.equal(s.got[0].head["x-api-key"], "k");
  assert.equal(s.got[0].head["anthropic-beta"], undefined);
});

test("Azure: its own header, the deployment's name, the API version", async (t) => {
  const h = home(t);
  const s = await stand(t);
  const r = await h.ask("azure/gpt-5", {
    AZURE_OPENAI_BASE_URL: `${s.url}/openai/v1`,
    AZURE_OPENAI_API_KEY: "az",
    AZURE_OPENAI_API_VERSION: "preview",
    AZURE_OPENAI_DEPLOYMENT_NAME_MAP: "other=x,gpt-5=my-five",
  });
  assert.equal(r.code, 0, r.err);
  assert.equal(s.got[0].path, "/openai/v1/responses?api-version=preview");
  assert.equal(s.got[0].head["api-key"], "az");
  assert.equal(s.got[0].head.authorization, undefined);
  assert.equal(s.got[0].body.model, "my-five");
});

test("Anthropic Foundry: bearer token, own headers, the gateway's address", async (t) => {
  const h = home(t);
  const s = await stand(t);
  const r = await h.ask("anthropic/claude-x", {
    CLAUDE_CODE_USE_FOUNDRY: "true",
    FOUNDRY_BASE_URL: s.url,
    ANTHROPIC_FOUNDRY_API_KEY: "found",
    ANTHROPIC_API_KEY: "plain",
    ANTHROPIC_CUSTOM_HEADERS: "user-id: me, team: a",
  });
  assert.equal(r.code, 0, r.err);
  const [one] = s.got;
  assert.equal(one.path, "/v1/messages");
  assert.equal(one.head.authorization, "Bearer found");
  assert.equal(one.head["x-api-key"], undefined);
  assert.equal(one.head["user-id"], "me");
  assert.equal(one.head.team, "a");
  assert.equal(one.head["anthropic-beta"], undefined);
});

test("Foundry's client certificate and extra authority go with the request", async (t) => {
  const h = home(t);
  const at = (f) => join(h.root, f);
  const openssl = (...words) => execFileSync("openssl", words, { stdio: "ignore", cwd: h.root });
  openssl(
    "req",
    "-x509",
    "-newkey",
    "rsa:2048",
    "-nodes",
    "-days",
    "1",
    "-subj",
    "/CN=ca",
    "-keyout",
    "ca.key",
    "-out",
    "ca.pem",
  );
  for (const [who, more] of [
    ["server", "subjectAltName=IP:127.0.0.1"],
    ["client", "extendedKeyUsage=clientAuth"],
  ]) {
    writeFileSync(at(`${who}.ext`), more);
    openssl(
      "req",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-subj",
      `/CN=${who}`,
      "-keyout",
      `${who}.key`,
      "-out",
      `${who}.csr`,
    );
    openssl(
      "x509",
      "-req",
      "-in",
      `${who}.csr`,
      "-CA",
      "ca.pem",
      "-CAkey",
      "ca.key",
      "-CAcreateserial",
      "-days",
      "1",
      "-extfile",
      `${who}.ext`,
      "-out",
      `${who}.pem`,
    );
  }
  const s = await stand(t, {
    key: readFileSync(at("server.key")),
    cert: readFileSync(at("server.pem")),
    ca: readFileSync(at("ca.pem")),
    requestCert: true,
    rejectUnauthorized: true,
  });
  const env = {
    CLAUDE_CODE_USE_FOUNDRY: "1",
    FOUNDRY_BASE_URL: s.url,
    ANTHROPIC_FOUNDRY_API_KEY: "found",
    NODE_EXTRA_CA_CERTS: at("ca.pem"),
    // One as a path and one as its text.
    CLAUDE_CODE_CLIENT_CERT: at("client.pem"),
    CLAUDE_CODE_CLIENT_KEY: readFileSync(at("client.key"), "utf8"),
  };
  const r = await h.ask("anthropic/claude-x", env);
  assert.equal(r.code, 0, r.err);
  assert.equal(s.got.length, 1);
  const alone = await h.ask("anthropic/claude-x", { ...env, CLAUDE_CODE_CLIENT_KEY: "" });
  assert.match(alone.err, /go together/);
});

test("a gateway serves each family of models its own way", async (t) => {
  const h = home(t);
  const s = await stand(t);
  h.settings({
    providers: {
      commandcode: { url: `${s.url}/cc` },
      "cloudflare-ai-gateway": { url: `${s.url}/cf` },
    },
  });
  for (const model of ["claude-x", "gpt-x", "glm"]) {
    const r = await h.ask(`commandcode/${model}`, { COMMANDCODE_API_KEY: "c" });
    assert.equal(r.code, 0, r.err);
  }
  for (const model of ["anthropic/claude-x", "@cf/meta/llama", "mistral/large"]) {
    const r = await h.ask(`cloudflare-ai-gateway/${model}`, { CLOUDFLARE_AI_GATEWAY_API_KEY: "g" });
    assert.equal(r.code, 0, r.err);
  }
  assert.deepEqual(
    s.got.map((x) => x.path),
    [
      "/cc/messages",
      "/cc/responses",
      "/cc/chat/completions",
      "/cf/anthropic/v1/messages",
      "/cf/workers-ai/v1/chat/completions",
      "/cf/compat/chat/completions",
    ],
  );
  assert.equal(s.got[3].head["cf-aig-authorization"], "Bearer g");
  assert.equal(s.got[3].body.model, "claude-x");
});

test("an address from the environment takes the place of ours", async (t) => {
  const h = home(t);
  const s = await stand(t);
  const port = s.url.split(":").at(-1);
  for (const [model, env] of [
    ["ollama/q", { OLLAMA_HOST: `127.0.0.1:${port}` }],
    ["litellm/q", { LITELLM_BASE_URL: `${s.url}/v1`, LITELLM_API_KEY: "l" }],
    ["lm-studio/q", { LM_STUDIO_BASE_URL: `${s.url}/v1` }],
  ]) {
    const r = await h.ask(model, env);
    assert.equal(r.code, 0, `${model}: ${r.err}`);
  }
  assert.deepEqual(
    s.got.map((x) => x.path),
    Array(3).fill("/v1/chat/completions"),
  );
});

test("disabledProviders and enabledModels keep models from use", async (t) => {
  const h = home(t);
  const s = await stand(t);
  const providers = { kilo: { url: s.url }, groq: { url: s.url } };
  const env = { KILO_API_KEY: "k", GROQ_API_KEY: "g" };
  h.settings({
    providers,
    disabledProviders: ["kilo", { path: join(h.root, "src"), providers: ["groq"] }],
  });
  for (const name of ["kilo", "groq"]) {
    const r = await h.ask(`${name}/x`, env);
    assert.match(r.err, new RegExp(`the provider ${name} is in disabledProviders`));
  }
  h.settings({ providers, disabledProviders: [{ path: "/nowhere", providers: ["groq"] }] });
  assert.equal((await h.ask("groq/x", env)).code, 0);
  h.settings({ providers, enabledModels: ["kilo/qwen*"] });
  assert.equal((await h.ask("kilo/qwen3", env)).code, 0);
  assert.match((await h.ask("groq/x", env)).err, /groq\/x is not one of enabledModels/);
  assert.equal(s.got.length, 2);
});

test("providers.kimiApiFormat: Kimi Code is spoken to either way", async (t) => {
  const at = await stand(t);
  for (const [format, path] of [
    [undefined, "/chat/completions"],
    ["openai", "/chat/completions"],
    ["anthropic", "/messages"],
  ]) {
    const h = home(t);
    h.settings({
      providers: { "kimi-code": { url: `${at.url}/coding/v1` }, kimiApiFormat: format },
    });
    const ran = await h.ask("kimi-code/kimi-for-coding", { KIMI_API_KEY: "k-9" });
    assert.match(ran.out, /hi/, ran.err);
    assert.equal(at.got.at(-1).path, `/coding/v1${path}`);
  }
});
