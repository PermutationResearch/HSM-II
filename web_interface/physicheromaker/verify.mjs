import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const engineOnly = readFileSync(resolve(here, "physicheromaker.js"), "utf8");
const templates = readFileSync(resolve(here, "shader-templates.js"), "utf8");
// The GLSL moved into shader-templates.js; the engine contract spans both.
const engine = engineOnly + templates;
const standalone = readFileSync(resolve(here, "physic-hero.js"), "utf8");
const presets = readFileSync(resolve(here, "presets.js"), "utf8");
const demo = readFileSync(resolve(here, "demo.html"), "utf8");
const readme = readFileSync(resolve(here, "README.md"), "utf8");

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function assertIncludes(source, needle, label) {
  assert(source.includes(needle), `${label} missing ${needle}`);
}

const engineContract = [
  "createPhysicHero",
  "setPreset",
  "setQuality",
  "setDotMode",
  "setPalette",
  "setView",
  "setSpeed",
  "setInteraction",
  "setPointerEffect",
  "setSeed",
  "setTuning",
  "warmVariant",
  "exportRecipe",
  "exportRecipeUrl",
  "applyRecipe",
  "createSeededRandom",
  "getRaymarchFragment",
  "SIMULATION_SCALE",
  "DISABLED_MOUSE_EFFECT_IDS",
  "createSimulationTarget",
  "buildSimulationMaterial",
  "stepSimulation",
  "resetRippleFeedback",
  "previousEffect",
  "tPrevSimulation",
  "tSimulation",
  "uSimulationMix",
  "uSimMode",
  "uWarp",
  "uTwist",
  "uFieldScale",
  "uMouseEffect",
  "uMouseStrength",
  "uMouseRippleOrigin",
  "uMouseRippleUv",
  "uMouseRippleAge",
  "uMouseRippleEnergy",
  "lastImpulseAt",
  "targetDelta",
  "MOUSE_EFFECTS",
  "MAX_SHADER_CACHE",
  "IntersectionObserver",
  "ResizeObserver",
  "visibilitychange",
  "requestAnimationFrame",
  "MARCH_STEPS",
  "AO_STEPS",
  "SHADOW_STEPS",
  "buildRaymarchFragment",
  "buildPostShader",
  "simulationGradient",
  "screenRippleEnvelope",
  "screenRippleOffset",
  "density",
  "memory",
  "mouseWarp",
  "mouseFieldSDF",
  "effectiveEffect",
  "GRAYSCOTT_STEPS_PER_FRAME",
  "dynamics.tick",
];

// Render-quality upgrades that must not silently regress.
const renderContract = [
  "acesTonemap",
  "Tetrahedral gradient",
  "k.xyy * sceneSDF",
  "Over-relaxed sphere tracing",
  "MARCH_RELAX",
  "travel -= prevStep",
  "#define DETAIL",
];

// Adaptive-performance contract: eco floor tier, internal render scaling,
// and a watchdog that can upgrade as well as downgrade without bouncing.
const adaptiveContract = [
  "renderScale",
  "fpsCeiling",
  "fps-downgrade",
  "fps-upgrade",
  "failedTiers",
  "goodWindows",
];

// Heavy presets must shed shader work at low detail.
const detailContract = ["RAIN_STRIDE", "PACKET_SEGS", "KNOT_SEGS", "LORENZ_DRAW", "FLUX_SEGS", "ALFVEN_KNOTS"];

// Standalone engine + custom element contract.
const standaloneContract = [
  "createStandalonePhysicHero",
  "customElements.define(\"physic-hero\"",
  "PhysicHeroElement",
  "observedAttributes",
  "webgl2",
  "WEBGL_lose_context",
  "exportRecipeUrl",
  "applyRecipe",
  "GRAYSCOTT_STEPS_PER_FRAME",
  "uniform3fv",
];
assert(!standalone.includes("from \"three\""), "standalone engine must not import three.js");
assert(!standalone.includes("three/examples"), "standalone engine must not import three.js examples");
assert(
  standalone.includes('if (name === "auto")') && standalone.includes("qualityLocked = false"),
  "standalone setQuality(auto) must unlock adaptive quality",
);
assert(
  standalone.includes('this.hero.setQuality(newValue || "auto")'),
  "custom-element quality removal/auto transition must reach the engine",
);
assert(
  standalone.includes("setQuality(recipe.quality)"),
  "standalone recipe application must restore auto as well as locked tiers",
);

const presetContract = [
  "QUALITY_TIERS",
  "DOT_MODES",
  "metaballs",
  "lightningField",
  "beadGraph",
  "crystalOrbits",
  "liquidRibbons",
  "eventHorizon",
  "auroraSheets",
  "circuitGlass",
  "coralAgents",
  "topoStack",
  "magneticFilaments",
  "dataRain",
  "petalEngine",
  "vortexLens",
  "prismTowers",
  "gyroidField",
  "lorenzThreads",
  "voronoiCells",
  "waveInterference",
  "kaleidoFold",
  "gravityWell",
  "membraneModes",
  "quasicrystalField",
  "reactionBands",
  "lissajousKnot",
  "PHYSIC_KERNEL_MARKERS",
  "barycentricMass",
  "orbitalTrail",
  "lagrangePoint",
  "membraneHeight",
  "springAnchor",
  "strainLine",
  "quasiWave",
  "phasonShift",
  "braggNode",
  "cross",
  "ring",
  "hex",
  "matrix",
  "heroSDF",
];

const demoContract = [
  "./physicheromaker.js",
  "./data.js",
  "physic-hero-stage",
  "random-button",
  "seed-input",
  "mutation-list",
  "speed-control",
  "pointer-list",
  "pointer-strength",
  "typing-list",
  "copy-recipe-button",
  "idea-list",
  "preset-list",
  "view-list",
  "quality-list",
  "dot-list",
  "palette-list",
  "recipe-tab-list",
  "recipe-import-input",
  "import-recipe-button",
  "hero.exportRecipe",
  "hero.exportRecipeUrl",
  "hero.applyRecipe",
  "hero.setTuning",
  "hero.setSpeed",
  "hero.setInteraction",
  "hero.setView",
  "aria-live",
  "radiogroup",
  "prefers-reduced-motion",
];

const flagshipPhysics = {
  liquidRibbons: ["ribbonSheetField", "pinchNode", "shear", "laminar"],
  circuitGlass: ["busTrace", "chip", "pulse", "glassGrid"],
  prismTowers: ["cityTower", "skyBridge", "floors", "crown"],
  eventHorizon: ["ergosphereVoid", "photonRing", "lensingBand", "accretionRibbon", "polarJet"],
  auroraSheets: ["plasmaCurtainSheet", "fieldAlignedRib", "ionKnot", "striation"],
  topoStack: ["terrainHeight", "contourIsoBand", "faultLine", "surveyPin"],
  magneticFilaments: ["fieldLinePoint", "fluxRope", "currentLoop", "reconnectionSheet", "polarityCore"],
  dataRain: ["packetLane", "fallingPacket", "glyphShard", "parityGate", "diagonalTelemetryRail"],
  vortexLens: ["vortexWarp", "lensShell", "causticArc", "shearFin"],
  gravityWell: ["barycentricMass", "orbitalTrail", "lagrangePoint"],
  membraneModes: ["membraneHeight", "springAnchor", "strainLine"],
  quasicrystalField: ["quasiWave", "phasonShift", "braggNode", "penroseBand"],
  voronoiCells: ["voronoiSite", "voronoiF1F2"],
  lorenzThreads: ["uAttractorTrail", "createLorenzDynamics", "LORENZ_SIGMA", "LORENZ_RHO", "LORENZ_BETA"],
};

const bannedWeakLabels = [
  "Box SDF towers",
  "Box plate plus trace capsules",
  "Sinusoidal ribbon tubes",
  "Nested rings and central lens",
  "Crossing plasma field lines with a bright central attractor",
  "Vertical signal columns, falling nodes",
  "Layered contour islands",
  "Bounded wave sheets",
];

engineContract.forEach((needle) => assertIncludes(engine, needle, "engine"));
renderContract.forEach((needle) => assertIncludes(templates, needle, "shader-templates"));
standaloneContract.forEach((needle) => assertIncludes(standalone, needle, "standalone"));
presetContract.forEach((needle) => assertIncludes(presets, needle, "presets"));
demoContract.forEach((needle) => assertIncludes(demo, needle, "demo"));
adaptiveContract.forEach((needle) => {
  assertIncludes(engineOnly + presets, needle, "engine adaptive");
  assertIncludes(standalone + presets, needle, "standalone adaptive");
});
detailContract.forEach((needle) => assertIncludes(presets, needle, "detail scaling"));

for (const [family, markers] of Object.entries(flagshipPhysics)) {
  assertIncludes(presets, family, "presets flagship family");
  markers.forEach((marker) => assertIncludes(presets, marker, `${family} physics`));
}

for (const banned of bannedWeakLabels) {
  assert(!presets.includes(banned), `presets still contain weak label: ${banned}`);
  assert(!demo.includes(banned), `demo still contains weak label: ${banned}`);
}

// Ripple is a supported effect again, but the OLD broken math must never
// come back: no world-space halo rings, no SDF wave geometry. The finished
// implementation is screen-space refraction over the wave simulation.
assert(
  !engine.includes("sin(length(delta.xy) * 16.0 - uTime * 4.8)"),
  "ripple pointer mode regressed to the old non-impulse halo math",
);
assert(
  !engine.includes("float ringA = max(abs(length(q.xy) - front)"),
  "ripple pointer mode must not create SDF ring/tube geometry",
);
assert(
  !engine.includes("mouseRippleSignal"),
  "ripple pointer mode must stay screen-space and must not reintroduce world-space wave geometry",
);
assertIncludes(engine, "return grad * refraction * envelope", "screen-space ripple refraction");
assertIncludes(engine, "DISABLED_MOUSE_EFFECT_IDS.has(resolved)", "disabled-effect quarantine mechanism");
assertIncludes(engine, "new Set([])", "ripple must be enabled (empty disabled set)");
// The demo builds its pointer list from the shared data module, which must
// include ripple (asserted below in the executable data checks).
assertIncludes(demo, "POINTER_EFFECTS", "demo must source pointer effects from data.js");

// ---------------------------------------------------------------------------
// Executable checks: import the real modules in Node. These catch the class
// of bug that string contracts cannot (undefined identifiers, broken
// round-trips, schema drift).
// ---------------------------------------------------------------------------

const presetsModule = await import("./presets.js");
const templatesModule = await import("./shader-templates.js");
const recipeModule = await import("./recipe.js");
const dataModule = await import("./data.js");

// Quality tiers: eco floor + adaptive fields on every tier.
{
  const tiers = presetsModule.QUALITY_TIERS;
  assert(JSON.stringify(Object.keys(tiers)) === JSON.stringify(["eco", "low", "mid", "high"]), "quality tier order drifted");
  for (const [name, tier] of Object.entries(tiers)) {
    for (const field of ["detail", "renderScale", "fpsFloor", "fpsCeiling", "marchSteps", "aoSteps", "shadowSteps", "bloomSamples", "pixelRatio"]) {
      assert(Number.isFinite(tier[field]), `tier ${name} missing numeric ${field}`);
    }
  }
  assert(tiers.eco.renderScale < 1 && tiers.eco.aoSteps === 0 && tiers.eco.shadowSteps === 0, "eco tier must be a true floor");
  assert(tiers.eco.detail === 0 && tiers.high.detail === 3, "detail levels drifted");
}

const allPresets = Object.values(presetsModule.PHYSIC_HERO_PRESETS);
assert(allPresets.length === 25, `expected 25 presets, found ${allPresets.length}`);
for (const preset of allPresets) {
  for (const field of ["id", "label", "description", "speed", "gooeyness", "cameraDistance", "cameraOrbit", "viewMode", "viewScale", "mouseRadius", "clickRadius", "dotMode", "scanlines", "bloom", "exposure", "lightDir", "paletteA", "paletteB", "paletteC", "sdf", "albedo"]) {
    assert(preset[field] !== undefined, `preset ${preset.id} missing field ${field}`);
  }
  assert(preset.dotMode in presetsModule.DOT_MODES, `preset ${preset.id} has unknown dotMode ${preset.dotMode}`);
  // Every preset must produce a buildable fragment for every quality tier.
  for (const quality of Object.values(presetsModule.QUALITY_TIERS)) {
    const fragment = templatesModule.buildRaymarchFragment(preset, quality);
    assert(fragment.includes("heroSDF") && fragment.includes("heroAlbedo"), `fragment for ${preset.id} incomplete`);
    assert(fragment.includes(`#define MARCH_STEPS ${quality.marchSteps}`), `fragment for ${preset.id} missing march steps`);
  }
}

// Superseded shader blocks must stay deleted.
for (const dead of ["EVENT_HORIZON_SDF =", "MAGNETIC_FILAMENTS_SDF =", "DATA_RAIN_SDF =", "CURL_FLOW_SDF ="]) {
  assert(!presets.includes(`const ${dead}`), `dead shader block resurrected: ${dead}`);
}

// Lorenz dynamics must integrate and stay bounded.
{
  const dynamics = presetsModule.PHYSIC_HERO_PRESETS.lorenzThreads.dynamic();
  for (let i = 0; i < 60; i += 1) dynamics.tick(0.016, 1);
  const trail = dynamics.uniforms.uAttractorTrail.value;
  assert(trail.length >= 60, "lorenz trail too short");
  let motion = 0;
  for (let i = 0; i < trail.length; i += 1) {
    assert(Number.isFinite(trail[i]) && Math.abs(trail[i]) < 4, `lorenz trail diverged at ${i}: ${trail[i]}`);
    motion += Math.abs(trail[i]);
  }
  assert(motion > 1, "lorenz trail did not move");
}

// Recipe schema: round-trip, URL encoding, hostile input.
{
  const { normalizeRecipe, encodeRecipe, decodeRecipe, validateRecipe, RECIPE_PREFIX } = recipeModule;
  const recipe = normalizeRecipe({
    preset: "gyroidField",
    seed: "verify-seed",
    dots: "hex",
    view: { mode: 1, scale: 0.94, distance: 5.05, orbit: 0.28 },
    tuning: { warp: 0.3, twist: -0.4, fieldScale: 1.4 },
    motion: { speed: 0.85, pointer: "ripple", strength: 1.15 },
  });
  const encoded = encodeRecipe(recipe);
  assert(encoded.startsWith(RECIPE_PREFIX), "encoded recipe missing prefix");
  const decoded = decodeRecipe(encoded);
  assert(JSON.stringify(decoded) === JSON.stringify(recipe), "recipe did not round-trip through URL encoding");
  assert(decodeRecipe(`https://example.com/maker/#${encoded}`) !== null, "recipe must decode from a URL hash");
  assert(validateRecipe(recipe).ok, "normalized recipe must validate");
  assert(decodeRecipe("phr1.@@@garbage@@@") === null, "garbage must decode to null");
  const hostile = normalizeRecipe({ preset: "nope", view: { scale: 99 }, motion: { speed: -9, pointer: "hack" } });
  assert(hostile.preset === "metaballs" && hostile.view.scale <= 1.6 && hostile.motion.speed >= 0, "hostile recipe not clamped");
  assert(validateRecipe({ v: 99, preset: "gyroidField" }).ok === false, "future version must fail strict validation");
}

// Shared data module invariants.
{
  const { PALETTES, VIEWS, DESIGN_IDEAS, MUTATION_MODES, POINTER_EFFECTS, cosinePalette } = dataModule;
  assert(Object.keys(PALETTES).length >= 11, "palettes shrank");
  assert(Object.keys(VIEWS).length >= 9, "view lenses shrank");
  assert(DESIGN_IDEAS.length === 25, `expected 25 idea seeds, found ${DESIGN_IDEAS.length}`);
  for (const idea of DESIGN_IDEAS) {
    assert(presetsModule.PHYSIC_HERO_PRESETS[idea.preset], `idea ${idea.id} references unknown preset ${idea.preset}`);
    assert(PALETTES[idea.palette], `idea ${idea.id} references unknown palette ${idea.palette}`);
    assert(VIEWS[idea.view], `idea ${idea.id} references unknown view ${idea.view}`);
    assert(idea.dot in presetsModule.DOT_MODES, `idea ${idea.id} references unknown dot ${idea.dot}`);
    assert(idea.energy in MUTATION_MODES, `idea ${idea.id} references unknown energy ${idea.energy}`);
  }
  assert("ripple" in POINTER_EFFECTS, "pointer effects must include ripple");
  const cosine = cosinePalette({ a: [0.5, 0.5, 0.5], b: [0.5, 0.5, 0.5], c: [1, 1, 1], d: [0, 0.33, 0.67] });
  for (const stop of ["a", "b", "c"]) {
    assert(cosine[stop].every((channel) => channel >= 0 && channel <= 1), "cosine palette out of range");
  }
}

// Simulation template must carry both physics modes.
assertIncludes(templates, "Gray-Scott", "simulation");
assertIncludes(templates, "uSimMode", "simulation");
assert(templatesModule.SIM_MODES.wave === 0 && templatesModule.SIM_MODES.grayscott === 1, "SIM_MODES drifted");

// Demo module script must parse.
const demoModule = demo.match(/<script type="module">([\s\S]*?)<\/script>/)?.[1];
assert(demoModule, "demo missing module script");
const demoWithoutImport = demoModule
  .replace(
    /import\s*\{[\s\S]*?\}\s*from\s*"\.\/physicheromaker\.js";/,
    "const createPhysicHero = () => ({}); const PHYSIC_HERO_PRESETS = {}; const QUALITY_TIERS = {}; const DOT_MODES = {}; const MOUSE_EFFECTS = { glob: 0, bend: 1, ripple: 2, orbit: 3, repel: 4, spark: 5 }; const listPresets = () => []; const createSeededRandom = () => ({ value: () => 0.5, index: () => 0, pick: (items) => items[0] });",
  )
  .replace(/import\s*\{[\s\S]*?\}\s*from\s*"\.\/data\.js";/, "const PALETTES = {}, VIEWS = {}, DESIGN_IDEAS = [], MUTATION_MODES = {}, POINTER_EFFECTS = {}, TYPING_MODES = {}, MUTATION_RANGES = {}, PRESET_POOLS = {};")
  .replace(/import\s*\{[\s\S]*?\}\s*from\s*"\.\/recipe\.js";/, "const decodeRecipe = () => null, encodeRecipe = () => '';");
new Function(demoWithoutImport);

assertIncludes(readme, "Signed-distance-field", "README");
assertIncludes(readme, "Adaptive GPU quality", "README");
assertIncludes(readme, "physic-hero", "README");
assertIncludes(readme, "recipe", "README");
assert(!engine.includes("Math.random()"), "engine must use seeded randomness, not Math.random()");
assert(!standalone.includes("Math.random()"), "standalone must use seeded randomness, not Math.random()");
assert(!demo.includes("localhost"), "demo must not hard-code localhost");
assert(!demo.includes("Math.random()"), "demo random path must be crypto-backed/seeded");

console.log("physicheromaker PASS");
