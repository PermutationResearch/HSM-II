// Governed code-mode cell runtime (bead hsm-nanocodex-governed-code-mode-b5l,
// executor host arc).
//
// Provenance (Apache-2.0 §4): derived from nanocodex
// crates/nanocodex-tools/src/code_mode/runtime.js, pinned at commit
// 81386c9885c96c91fba235d634e391b198e660f1
// (https://github.com/gakonst/nanocodex, MIT OR Apache-2.0,
// Copyright (c) 2026 Nanocodex Contributors). Vendored reference source lives
// at third_party/nanocodex/; see its PROVENANCE.md.
//
// Modifications from upstream:
// - Runs as a file under the executor sandbox lane (Node --permission
//   --no-addons with fs-read scoped only to this runtime file, and a mandatory
//   zero-network kernel layer), never via `node --eval` of an unsandboxed
//   child. Upstream's workspace-anchored `require` is intentionally removed.
// - No other behavioural changes: the NDJSON stdin/stdout protocol, cell
//   helpers (text/image/generatedImage/notify/store/load/yield_control/exit),
//   the tools proxy, and error shapes are upstream's.

import readline from "node:readline";
import vm from "node:vm";

// Capture host capabilities in module lexical bindings, then remove them from
// the global realm before any AsyncFunction receives model-authored source.
// Function-constructor tricks can recover globalThis, but not these lexical
// bindings; the cell therefore cannot forge stdout protocol frames or obtain
// Node's getBuiltinModule escape hatch.
const hostProcess = process;
const lines = readline.createInterface({ input: hostProcess.stdin, crlfDelay: Infinity });
const executions = [];
const imageDetails = new Set(["auto", "low", "high", "original"]);
const imageHelperExpects =
  "image expects a non-empty image URL string or an object with image_url and optional detail";
const invalidImageOutput =
  "Tool call failed: invalid image output. Pass a base64 data URI instead";
const remoteImageOutput =
  "Tool call failed: remote image URLs are not supported in tool outputs. Pass a base64 data URI instead";
const jsonParse = JSON.parse;
const jsonStringify = JSON.stringify;
let wakeExecution;
let currentCell;

function send(value) {
  hostProcess.stdout.write(`${jsonStringify(value)}\n`);
}

function enqueueExecution(message) {
  if (wakeExecution) {
    const resolve = wakeExecution;
    wakeExecution = undefined;
    resolve(message);
  } else {
    executions.push(message);
  }
}

function nextExecution() {
  if (executions.length) return Promise.resolve(executions.shift());
  return new Promise((resolve) => { wakeExecution = resolve; });
}

lines.on("line", (line) => {
  let message;
  try {
    message = JSON.parse(line);
  } catch (error) {
    console.error("invalid code-mode host message", error);
    return;
  }

  if (message.type === "execute") {
    enqueueExecution(message);
    return;
  }
  if (
    message.type !== "tool_result" ||
    !currentCell ||
    currentCell.cellId !== message.cell_id
  ) {
    return;
  }

  const entry = currentCell.pending.get(message.id);
  if (!entry) return;
  currentCell.pending.delete(message.id);
  if (message.success) {
    entry.resolve(isolatedValue(message.value));
  } else {
    entry.reject(stringify(message.value));
  }
});

function stringify(value) {
  if (typeof value === "string") return value;
  if (value === undefined) return "undefined";
  try { return JSON.stringify(value); } catch { return String(value); }
}

function errorText(error) {
  return error && (error.stack || error.message) || String(error);
}

function storageKey(value, helper) {
  try {
    return `${value}`;
  } catch {
    throw `${helper} key must be a string`;
  }
}

function storedValue(key, value) {
  let encoded;
  try {
    encoded = jsonStringify(value);
  } catch (error) {
    throw errorText(error);
  }
  if (encoded === undefined) {
    throw `Unable to store ${jsonStringify(key)}. Only plain serializable objects can be stored.`;
  }
  return jsonParse(encoded);
}

function hardenCallable(callable) {
  Object.setPrototypeOf(callable, null);
  return Object.freeze(callable);
}

// Values crossing from the broker into the guest must not retain host-realm
// prototypes. A guest that can reach any host Function constructor can recover
// `process` even when the context global omits it.
function isolatedValue(value) {
  if (value === undefined) return undefined;
  const cloned = jsonParse(jsonStringify(value));
  const strip = (item) => {
    if (!item || typeof item !== "object") return item;
    for (const child of Object.values(item)) strip(child);
    Object.setPrototypeOf(item, null);
    return Object.freeze(item);
  };
  return strip(cloned);
}

function safeThenable(register) {
  const value = Object.create(null);
  value.then = hardenCallable((resolve, reject) => register(resolve, reject));
  return Object.freeze(value);
}

async function runCell(init) {
  const pending = new Map();
  const content = [];
  const stored = new Map(Object.entries(init.stored));
  const storedWrites = new Map();
  const timers = new Map();
  let nextId = 1;
  let nextTimerId = 1;
  currentCell = { cellId: init.cell_id, pending };

  const declaredTools = Object.create(null);
  const invokeTool = hardenCallable((name, input) => safeThenable((resolve, reject) => {
    const id = nextId++;
    pending.set(id, { resolve, reject });
    send({
      type: "tool_call",
      cell_id: init.cell_id,
      id,
      name,
      input: storedValue("tool input", input),
    });
  }));
  for (const definition of init.tools) {
    declaredTools[definition.name] = hardenCallable(
      (input) => invokeTool(definition.name, input),
    );
  }
  const tools = new Proxy(declaredTools, {
    get(target, property) {
      if (typeof property !== "string") return Reflect.get(target, property);
      return target[property] || hardenCallable((input) => invokeTool(property, input));
    },
  });
  Object.freeze(tools);

  const text = hardenCallable((value) => {
    content.push({ type: "input_text", text: stringify(value) });
  });

  const notify = hardenCallable((value) => {
    const notification = stringify(value);
    if (!notification.trim()) throw "notify expects non-empty text";
    send({
      type: "notify",
      cell_id: init.cell_id,
      text: notification,
    });
  });

  const image = hardenCallable((value, detail) => {
    let imageUrl;
    let embeddedDetail;
    if (typeof value === "string") {
      imageUrl = value;
    } else if (
      value &&
      typeof value === "object" &&
      !Array.isArray(value) &&
      typeof value.image_url === "string"
    ) {
      imageUrl = value.image_url;
      embeddedDetail = value.detail;
    } else {
      throw imageHelperExpects;
    }

    if (!imageUrl) {
      throw imageHelperExpects;
    }
    const separator = imageUrl.indexOf(":");
    if (separator < 0) {
      throw invalidImageOutput;
    }
    const scheme = imageUrl.slice(0, separator).toLowerCase();
    if (scheme === "http" || scheme === "https") {
      throw remoteImageOutput;
    }
    if (scheme !== "data") {
      throw invalidImageOutput;
    }

    const selectedDetail = detail != null
      ? detail
      : embeddedDetail != null
        ? embeddedDetail
        : "high";
    if (typeof selectedDetail !== "string") {
      throw "image detail must be one of: auto, low, high, original";
    }
    const normalizedDetail = selectedDetail.toLowerCase();
    if (!imageDetails.has(normalizedDetail)) {
      throw "image detail must be one of: auto, low, high, original";
    }

    content.push({
      type: "input_image",
      image_url: imageUrl,
      detail: normalizedDetail,
    });
  });

  const generatedImage = hardenCallable((value) => {
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      throw "generatedImage expects an image generation result object";
    }
    const outputHint = value.output_hint;
    if (outputHint !== undefined && typeof outputHint !== "string") {
      throw "generatedImage output_hint must be a string when provided";
    }
    image(value);
    if (outputHint !== undefined) {
      content.push({ type: "input_text", text: outputHint });
    }
  });

  const store = hardenCallable((key, value) => {
    const normalizedKey = storageKey(key, "store");
    const normalizedValue = storedValue(normalizedKey, value);
    stored.set(normalizedKey, normalizedValue);
    storedWrites.set(normalizedKey, normalizedValue);
  });

  const load = hardenCallable((key) => {
    const normalizedKey = storageKey(key, "load");
    return stored.has(normalizedKey) ? isolatedValue(stored.get(normalizedKey)) : undefined;
  });

  const yield_control = hardenCallable(() => {
    if (pending.size) {
      throw "yield_control() cannot run while nested tool calls are pending";
    }
    send({
      type: "yielded",
      cell_id: init.cell_id,
      content: content.splice(0),
      stored: Object.fromEntries(stored),
    });
    return safeThenable((resolve) => queueMicrotask(() => resolve(undefined)));
  });

  const EXIT = Symbol("exit");
  const exit = hardenCallable(() => { throw EXIT; });
  const schedule = (repeat, callback, delay, args) => {
    if (typeof callback !== "function") throw "timer callback must be a function";
    const id = nextTimerId++;
    const fire = () => {
      if (!repeat) timers.delete(id);
      try { callback(...args); } catch (error) { hostProcess.stderr.write(`${errorText(error)}\n`); }
    };
    const handle = repeat ? setInterval(fire, delay) : setTimeout(fire, delay);
    timers.set(id, { repeat, handle });
    return id;
  };
  const safeSetTimeout = hardenCallable((callback, delay = 0, ...args) =>
    schedule(false, callback, delay, args));
  const safeSetInterval = hardenCallable((callback, delay = 0, ...args) =>
    schedule(true, callback, delay, args));
  const clearTimer = hardenCallable((id) => {
    const timer = timers.get(id);
    if (!timer) return;
    timers.delete(id);
    if (timer.repeat) clearInterval(timer.handle);
    else clearTimeout(timer.handle);
  });
  const scriptConsole = Object.create(null);
  for (const level of ["log", "info", "warn", "error", "debug"]) {
    scriptConsole[level] = hardenCallable((...values) => {
      hostProcess.stderr.write(`${values.map(stringify).join(" ")}\n`);
    });
  }
  Object.freeze(scriptConsole);

  const guestGlobal = Object.create(null);
  Object.assign(guestGlobal, {
    tools,
    ALL_TOOLS: isolatedValue(init.tools),
    text,
    image,
    generatedImage,
    notify,
    store,
    load,
    yield_control,
    exit,
    console: scriptConsole,
    setTimeout: safeSetTimeout,
    clearTimeout: clearTimer,
    setInterval: safeSetInterval,
    clearInterval: clearTimer,
    process: undefined,
    fetch: undefined,
    WebSocket: undefined,
    EventSource: undefined,
    constructor: undefined,
  });
  const context = vm.createContext(guestGlobal, {
    name: `code-mode-cell-${init.cell_id}`,
    codeGeneration: { strings: false, wasm: false },
  });
  try {
    const script = new vm.Script(`"use strict"; (async () => {\n${init.source}\n})()`, {
      filename: `code-mode-cell-${init.cell_id}.js`,
    });
    try {
      await script.runInContext(context);
    } catch (error) {
      if (error !== EXIT) throw error;
    }
    send({
      type: "done",
      cell_id: init.cell_id,
      content,
      stored: Object.fromEntries(storedWrites),
    });
  } catch (error) {
    const message = errorText(error);
    send({
      type: "error",
      cell_id: init.cell_id,
      message,
      content,
      stored: Object.fromEntries(storedWrites),
    });
  } finally {
    for (const timer of timers.values()) {
      if (timer.repeat) clearInterval(timer.handle);
      else clearTimeout(timer.handle);
    }
    currentCell = undefined;
  }
}

async function main() {
  for (;;) {
    await runCell(await nextExecution());
  }
}

main().catch((error) => {
  console.error(error && (error.stack || error.message) || String(error));
  hostProcess.exitCode = 1;
});
