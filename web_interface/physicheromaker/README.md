# PhysicHeroMaker

`physicheromaker` is a reusable physics hero-animation system: a Signed-distance-field
raymarching engine, a preset library of 25 mathematical forms, a portable recipe format,
and a zero-dependency `<physic-hero>` element anyone can drop into a page.

It preserves the discipline of the original THE WEBSITE hero:

- One full-screen WebGL surface, not hundreds of DOM nodes.
- Signed-distance-field raymarching for smooth "physical" forms.
- A cheap CRT/dot post-process pass for the screen texture.
- Adaptive GPU quality tiers with DPR caps and compile-time raymarch step counts.
- Runtime shader rebuild when quality changes, so `MARCH_STEPS` and `AO_STEPS` really change.
- Runtime animation speed control that changes shader time without rebuilding.
- Offscreen pause, tab-visibility pause, resize debouncing, pointer damping, and reduced-motion fallback.
- Deterministic recipe seeds; the same recipe reproduces the same hero anywhere.

## Files

| File | Role |
| --- | --- |
| `shader-templates.js` | All GLSL: raymarch template, CRT post pass, dual-mode simulation pass. Shared by both engines. |
| `presets.js` | 25 SDF families, quality tiers, dot modes, Lorenz dynamics. |
| `data.js` | Palettes, camera lenses, idea seeds, mutation ranges — single source of truth. |
| `recipe.js` | Recipe schema v1: normalize, validate, URL encode/decode. |
| `physicheromaker.js` | Workbench engine (three.js) with the full runtime API. |
| `physic-hero.js` | **Standalone engine — zero dependencies, raw WebGL — and the `<physic-hero>` custom element.** |
| `demo.html` | The workbench: explore, mutate, and export recipes. |
| `standalone.html` | Proof page for the custom element (multi-instance, no CDN). |
| `verify.mjs` | Contract tests + executable Node tests (registry invariants, recipe round-trip, Lorenz integration). |

## Quick start: the plugin

```html
<script type="module" src="./physicheromaker/physic-hero.js"></script>

<physic-hero preset="gyroidField" seed="launch-day" palette="aurora" dots="hex"></physic-hero>
```

No three.js, no CDN, no build step. Attributes: `preset`, `seed`, `palette` (name or JSON),
`dots`, `quality` (`auto|low|mid|high`), `speed`, `pointer`, `pointer-strength`, `view`
(lens name or JSON), and `recipe` (an encoded `phr1.` string, which overrides the rest).
The declarative form `<physic-hero recipe="phr1...."></physic-hero>` reproduces a saved
workbench hero exactly.

## Recipes

A recipe is the portable description of a hero. The workbench exports it four ways
(JS snippet, JSON, URL string, element tag) and every form round-trips:

```js
import { encodeRecipe, decodeRecipe } from "./physicheromaker/recipe.js";

const url = hero.exportRecipeUrl();      // "phr1.eyJ2IjoxLCJwcmVzZXQiOi..."
otherHero.applyRecipe(url);              // same hero, anywhere
```

Schema v1: `{ v, seed, preset, quality, dots, palette{a,b,c}, view{mode,scale,distance,orbit},
tuning{seed,warp,twist,fieldScale}, motion{speed,pointer,strength} }`. Unknown values degrade
to the nearest valid recipe instead of throwing.

## Workbench engine API

```js
import { createPhysicHero } from "./physicheromaker/physicheromaker.js";

const hero = createPhysicHero({
  mount: "#crt-frame",
  preset: "metaballs",
  quality: "auto",
  seed: "company-os-proof",
  recipe,                    // optional: apply a saved recipe at construction
});

hero.setPreset("lightningField");
hero.setQuality("mid");
hero.setDotMode("diamond");
hero.setView({ viewMode: 1, viewScale: 0.94, cameraDistance: 5.05, cameraOrbit: 0.28 });
hero.setPalette({ a: [0.95, 0.97, 1.0], b: [0.32, 0.58, 1.0], c: [0.9, 0.38, 1.0] });
hero.setSeed("company-os-proof:enterprise:3");
hero.setSpeed(0.85);
hero.setInteraction({ effect: "ripple", strength: 1.15 });
hero.setTuning({ warp: 0.3, twist: -0.2, fieldScale: 1.3 });
hero.warmVariant("gyroidField");
console.log(hero.exportRecipe());
console.log(hero.exportRecipeUrl());
```

`createStandalonePhysicHero` in `physic-hero.js` exposes the same API without three.js.

## The physics

Real mathematics, clearly labeled:

- `gyroidField` — the triply periodic minimal surface `sin x cos y + sin y cos z + sin z cos x`.
- `quasicrystalField` — fivefold plane-wave interference with phason drift.
- `waveInterference` — three-source spherical wave superposition.
- `voronoiCells` — true 3D Voronoi: 27-cell F1/F2 nearest-site search, walls from `F2 - F1`.
- `lorenzThreads` — the actual Lorenz ODE (sigma 10, rho 28, beta 8/3) integrated on the CPU
  each frame; the shader skins the live trail with tapered capsules.
- `reactionBands` — a live Gray-Scott reaction-diffusion simulation feeds the surface color;
  pointer painting injects growth.
- `membraneModes`, `gravityWell`, `eventHorizon`, `magneticFilaments` and the rest —
  stylized physics built from capsule skeletons, height fields, domain folds, and 1/r lens warps.

Pointer effects: `glob`, `bend`, `ripple` (a damped wave-equation simulation with screen-space
refraction and caustics), `orbit`, `repel`, `spark`. Keep ripple screen-space/refraction based
so it does not become SDF tube geometry again — verify.mjs guards this.

## Rendering upgrades

- ACES tone mapping on the raymarch output.
- Tetrahedral 4-tap normals (was 6-tap central differences).
- Over-relaxed sphere tracing (1.4x steps with conservative fallback on overshoot).
- Dual-mode ping-pong simulation pass: damped wave equation or Gray-Scott, selected per preset.
- Per-preset dynamic uniforms with a CPU `tick()` (used by the Lorenz attractor).

## Demo

Serve `web_interface` and open the workbench:

```bash
cd web_interface
python3 -m http.server 4242
```

- Workbench: `/physicheromaker/demo.html` — 25 idea seeds, seeded Random Hero with
  mutation modes (enterprise, calm, kinetic, strange), tabbed recipe export, recipe import.
- Standalone: `/physicheromaker/standalone.html` — the custom element with no framework.

## Performance model

The scene is a single full-screen quad; geometry comes from shader math, and the whole
system is built to hold 60fps on anything with a GPU:

- **Four quality tiers** — `eco / low / mid / high`. Eco is a true floor: 34 march steps,
  no AO, no soft shadows, 2 bloom taps, and a **0.62 internal render scale** (the canvas
  upscales in CSS; the CRT dot mask makes the lower resolution read as intentional).
  Low renders at 0.85 scale.
- **Per-tier shader detail** — every fragment is compiled with a `DETAIL` define (0–3).
  The expensive presets shed real work below mid: magneticFilaments drops to 5 rope
  segments and 2 knots; dataRain
  to 4 lanes and 3 packet segments; lissajousKnot to 9 segments; lorenzThreads draws 18 of
  its 28 trail points. Gray-Scott runs 2 substeps per frame instead of 4.
- **Bidirectional FPS watchdog** — below a tier's floor for one 2.4s window, it downgrades
  (and remembers the failed tier); above the tier's ceiling for two consecutive windows,
  it upgrades — but never back into a tier the device already failed, so it cannot
  flip-flop. `quality: "auto"` starts from GPU detection (software renderers and old
  mobile GPUs start at eco) and converges from there.
- DPR is capped per tier, rendering pauses when the tab or the element is not visible,
  and reduced-motion renders one static frame. Pointer interaction is damped in uniforms,
  not layout. Shader source strings are cached in a small LRU-style map, so repeated
  preset exploration does not rebuild the same template string forever.

Do not add layout-changing animation, scroll-bound work, large blur filters, or per-frame DOM
updates to this path.

## Verification

```bash
node physicheromaker/verify.mjs
```

Runs string contracts on every file plus executable checks: the preset registry imports in
Node and every preset builds a fragment for every quality tier, the Lorenz dynamics integrate
and stay bounded, recipes round-trip through URL encoding, hostile recipes clamp instead of
throwing, and the shared data module stays consistent with the registry.
