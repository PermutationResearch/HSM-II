import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const version = "0.4.0";
const checksum = "68f781094d119ab6428d0d4d50bd8718b8226916c8274345ac268562848ecccf";
const root = fileURLToPath(new URL("../", import.meta.url));
const destination = path.join(root, "public/vendor/effectcraft", version);
function configureRenderer() {
  const entry = path.join(destination, "index.html");
  let html = readFileSync(entry, "utf8");
  const marker =
    "// Company OS: stable WebGL UI; WebGPU is opt-in until device-loss recovery works upstream.";
  if (html.includes(marker)) return;
  const anchor = "    const t0 = performance.now();";
  if (!html.includes(anchor))
    throw new Error("Unsupported EffectCraft bootstrap: renderer configuration anchor missing");
  html = html.replace(
    anchor,
    `    ${marker}
    if (!new URLSearchParams(location.search).has("webgpu")) {
      Object.defineProperty(navigator, "gpu", { value: undefined });
    }
${anchor}`,
  );
  writeFileSync(entry, html);
}
if (
  existsSync(path.join(destination, "index.html")) &&
  existsSync(path.join(destination, "effectcraft_web_bg.wasm"))
) {
  configureRenderer();
  process.exit(0);
}
// Stage beside the destination so rename stays atomic even when /tmp is a separate mount.
const parent = path.dirname(destination);
mkdirSync(parent, { recursive: true });
const work = mkdtempSync(path.join(parent, ".company-effectcraft-"));
try {
  const archive = path.join(work, "release.zip");
  if (process.argv[2]) {
    writeFileSync(archive, readFileSync(process.argv[2]));
  } else {
    const response = await fetch(
      `https://github.com/storytold/effectcraft/releases/download/v${version}/effectcraft-web-${version}.zip`,
    );
    if (!response.ok) throw new Error(`EffectCraft download failed: ${response.status}`);
    writeFileSync(archive, Buffer.from(await response.arrayBuffer()));
  }
  if (createHash("sha256").update(readFileSync(archive)).digest("hex") !== checksum)
    throw new Error("EffectCraft release checksum mismatch");
  execFileSync("unzip", ["-q", archive, "-d", work]);
  renameSync(path.join(work, `effectcraft-web-${version}`), destination);
  configureRenderer();
  console.log(`Installed EffectCraft ${version} (SHA-256 verified)`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
