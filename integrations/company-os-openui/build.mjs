import { build } from "esbuild";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { library, libraryVersion } from "./catalog.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const check = process.argv.includes("--check");
const desktop = process.argv.includes("--desktop");
const { outputFiles } = await build({ entryPoints: [path.join(here, "renderer.mjs")], write: false, bundle: true, minify: true, format: "iife", target: "es2020", define: { "process.env.NODE_ENV": '"production"' }, legalComments: "eof" });
const serverBuild = await build({ metafile: true, entryPoints: [path.join(here, "server-entry.mjs")], write: false, bundle: true, minify: true, format: "cjs", platform: "node", target: "node18", tsconfig: path.join(repo, "web/company-console/tsconfig.json"), legalComments: "eof" });
const forbiddenServerInputs = Object.keys(serverBuild.metafile.inputs).filter(input =>
  /(?:^|\/)node_modules\/(?:react(?:-dom)?|@openuidev\/react-lang)(?:\/|$)/.test(input)
  || /(?:^|\/)(?:renderer|library|forms|pricing)\.mjs$/.test(input));
if (forbiddenServerInputs.length) throw new Error(`Server compiler imports browser render code: ${forbiddenServerInputs.join(", ")}`);
const serverCompiler = serverBuild.outputFiles[0].text;
const prompt = `Company OS supports inline visuals with local calculators and validated forms (${libraryVersion}). Use a fenced block labeled openui when a chart, comparison, table, card, form, grounded record, pricing calculator, or structured explanation helps the user's goal. Keep prose and citations outside the block. Never invent measurements; identify units and sources, and label illustrative data. Use only this library. PricingCalculator keeps seat adjustments local and does not execute any action; provide grounded or explicitly illustrative prices. Form fields use name, label, type (text, textarea, number, select, checkbox), optional initialValue, required, options (select), min and max (number). Form id must be unique and stable. Inline chat forms are previews with submission disabled. Submit forms only after publication to an accepted run-linked interactive Surface. To publish source, use the governed company_os_openui tool with operation publish, source, title, the current live operator-chat run_id, and a stable idempotency_key; the server compiles and stores inert snapshots. Read with operation read and surface_id. Never invent a run identity or construct snapshot chunks manually. Publication requires the existing approved runtime principal, and submission requires that live operator-chat run. Form submission passes values to governed host review; it does not execute arbitrary actions. GroundedRecord uses only an authorized task:UUID or memory:UUID bindingId; record data comes from the server. Do not use Query, Mutation, state, actions, URLs, HTML, scripts, or external resources.\n\n${library.prompt({ preamble: "The following syntax applies only INSIDE an openui fenced block. The rest of your response is ordinary Markdown.", toolCalls: false, bindings: false })}\n\nWrap ONLY the OpenUI program in the openui fence; the surrounding reply remains normal Markdown.\n`;
const interactiveGuidance = `Interactive answer components are local, bounded controls. FormulaTool evaluates postfix arithmetic tokens such as ["@total","@people","/"]; every input must have a unique id and an initial value within min/max. RouteExplorer accepts stops with sourced latitude/longitude, category, summary, and suggested (false means initially included); its straight connection lines are not directions and its edits stay local. SpatialExplorer accepts labeled 3D points and edges by point id; identify illustrative geometry. Do not fabricate coordinates or measurements. These local controls make no model call and do not persist or submit state. If the user needs the agent to act on values, use a published Form through the governed Surface path.`;
const generatedPrompt = prompt.replace("Wrap ONLY the OpenUI program", `${interactiveGuidance}\n\nWrap ONLY the OpenUI program`);
// Native uses the same authenticated compiler and governed Surface contract.
const nativePrompt = generatedPrompt.replace("Wrap ONLY the OpenUI program", "In Zeron, prefer OpenUI when this catalog covers the request. Use the existing isolated t3-html path only for a custom interactive layout this catalog cannot express; it has no network or host access.\n\nWrap ONLY the OpenUI program");
const packages = ["@openuidev/react-lang", "@openuidev/lang-core", "@openuidev/observability", "react", "react-dom", "scheduler", "zod"];
const notices = [];
for (const name of packages) {
  const location = path.join(here, "node_modules", name);
  const metadata = JSON.parse(await readFile(path.join(location, "package.json"), "utf8"));
  let license;
  for (const filename of ["LICENSE", "LICENSE.md", "LICENSE.txt"]) {
    try { license = await readFile(path.join(location, filename), "utf8"); break; }
    catch (cause) { if (cause.code !== "ENOENT") throw cause; }
  }
  if (!license) throw new Error(`Missing license text for ${name}`);
  notices.push(`${name} ${metadata.version}\n${license}`);
}
const notice = notices.join("\n\n---\n\n");
// Carry full licenses in every distributed runtime, including the native binary.
const renderer = Buffer.from(`${outputFiles[0].text}\n/*\n${notice.replaceAll("*/", "* /")}\n*/\n`);
if (renderer.length > 1536 * 1024) throw new Error("Packaged OpenUI renderer exceeds the trusted asset budget.");
const packagedCompiler = `${serverCompiler}\n/*\n${notice.replaceAll("*/", "* /")}\n*/\n`;
if (Buffer.byteLength(packagedCompiler) > 1536 * 1024) throw new Error("Packaged OpenUI server compiler exceeds the trusted asset budget.");
let destinations = [
  ["integrations/company-os-openui/dist", "renderer.js", renderer],
  ["integrations/company-os-openui/dist", "server-compiler.js", packagedCompiler],
  ["integrations/company-os-openui/dist", "prompt.txt", generatedPrompt],
  ["integrations/company-os-openui/dist", "native-prompt.txt", nativePrompt],
  ["integrations/company-os-openui/dist", "THIRD_PARTY_NOTICES.txt", notice],
  ["web/company-console/public/vendor/openui", "renderer.js", renderer],
  ["web/company-console/public/vendor/openui", "THIRD_PARTY_NOTICES.txt", notice],
  ["web/company-console/app/lib/generated", "openui-prompt.ts", `// Generated by integrations/company-os-openui/build.mjs\nexport const OPENUI_PROMPT = ${JSON.stringify(generatedPrompt)};\n`],
];
// Publishing into the independent desktop repository always requires opt-in.
if (desktop) {
  await readFile(path.join(repo, "external/company-os-desktop/Cargo.toml"));
  destinations = [
    ["external/company-os-desktop/crates/ui/assets/openui", "renderer.js", renderer],
    ["external/company-os-desktop/crates/engine/assets/openui", "prompt.txt", nativePrompt],
  ];
}
for (const [directory, name, content] of destinations) {
  const destination = path.join(repo, directory, name);
  if (check) {
    const existing = await readFile(destination);
    if (!existing.equals(Buffer.from(content))) throw new Error(`Stale generated OpenUI asset: ${destination}`);
  } else {
    await mkdir(path.dirname(destination), { recursive: true });
    await writeFile(destination, content);
  }
}
console.log(`OpenUI ${libraryVersion}: ${renderer.length} bytes; ${check ? "generated assets verified" : "generated shared prompt and client assets"}.`);
