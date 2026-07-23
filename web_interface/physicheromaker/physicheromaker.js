import * as THREE from "three";
import { EffectComposer } from "three/examples/jsm/postprocessing/EffectComposer.js";
import { RenderPass } from "three/examples/jsm/postprocessing/RenderPass.js";
import { ShaderPass } from "three/examples/jsm/postprocessing/ShaderPass.js";
import {
  DOT_MODES,
  PHYSIC_HERO_PRESETS,
  QUALITY_TIERS,
  getPreset,
  listPresets,
} from "./presets.js";
import {
  SIM_MODES,
  SIMULATION_FRAGMENT,
  VERTEX_SHADER,
  buildPostFragment,
  buildRaymarchFragment,
} from "./shader-templates.js";
import { RECIPE_VERSION, decodeRecipe, encodeRecipe, normalizeRecipe } from "./recipe.js";

const DEFAULT_PRESET = "metaballs";
const QUALITY_ORDER = ["eco", "low", "mid", "high"];
const MAX_SHADER_CACHE = 24;
const SIMULATION_SCALE = 0.5;
const MIN_SIMULATION_SIZE = 96;
const MAX_SIMULATION_SIZE = 768;
const GRAYSCOTT_STEPS_PER_FRAME = 4;
const raymarchFragmentCache = new Map();

export const MOUSE_EFFECTS = {
  glob: 0,
  bend: 1,
  ripple: 2,
  orbit: 3,
  repel: 4,
  spark: 5,
};
// Ripple is enabled again: the wave-equation simulation and screen-space
// refraction were finished and tuned. The disabled-set mechanism stays so a
// single line can quarantine an effect if it regresses.
const DISABLED_MOUSE_EFFECT_IDS = new Set([]);

function mouseEffectName(id) {
  const match = Object.entries(MOUSE_EFFECTS).find(([, value]) => value === id);
  return match ? match[0] : "bend";
}

function clamp01(value) {
  return Math.max(0, Math.min(1, value));
}

function clampRange(value, min, max) {
  return Math.max(min, Math.min(max, Number(value)));
}

function clampMotionSpeed(value) {
  return clampRange(Number.isFinite(Number(value)) ? Number(value) : 1, 0, 3);
}

function resolveMouseEffect(effect) {
  const fallback = MOUSE_EFFECTS.bend;
  const resolved = typeof effect === "number"
    ? clampRange(Math.round(effect), 0, Math.max(...Object.values(MOUSE_EFFECTS)))
    : MOUSE_EFFECTS[effect];
  if (resolved === undefined || DISABLED_MOUSE_EFFECT_IDS.has(resolved)) return fallback;
  return resolved;
}

function hashSeed(input) {
  let hash = 2166136261;
  const text = String(input || "physic-hero");
  for (let index = 0; index < text.length; index += 1) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, 16777619);
  }
  return hash >>> 0 || 1;
}

function normalizeSeed(seed) {
  return String(seed ?? "physic-hero").trim() || "physic-hero";
}

export function createSeededRandom(seed = "physic-hero") {
  let state = hashSeed(normalizeSeed(seed));
  return {
    value() {
      state += 0x6d2b79f5;
      let t = state;
      t = Math.imul(t ^ (t >>> 15), t | 1);
      t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    },
    index(length) {
      return Math.floor(this.value() * Math.max(1, length));
    },
    pick(items) {
      return items[this.index(items.length)];
    },
  };
}

function rememberShader(cache, key, value) {
  if (!cache.has(key) && cache.size >= MAX_SHADER_CACHE) {
    cache.delete(cache.keys().next().value);
  }
  cache.set(key, value);
  return value;
}

function getRaymarchFragment(preset, quality) {
  const key = `${preset.id}:${quality.label}:${quality.marchSteps}:${quality.aoSteps}:${quality.shadowSteps}`;
  return raymarchFragmentCache.get(key) || rememberShader(raymarchFragmentCache, key, buildRaymarchFragment(preset, quality));
}

function detectMobile() {
  return /Android|iPhone|iPad|iPod|webOS|BlackBerry|IEMobile|Opera Mini/i.test(navigator.userAgent)
    || (navigator.maxTouchPoints > 1 && window.innerWidth < 1024);
}

function detectGpuTier() {
  try {
    const canvas = document.createElement("canvas");
    const gl = canvas.getContext("webgl") || canvas.getContext("experimental-webgl");
    if (!gl) return "low";
    const ext = gl.getExtension("WEBGL_debug_renderer_info");
    const gpu = ext ? String(gl.getParameter(ext.UNMASKED_RENDERER_WEBGL)).toLowerCase() : "";
    if (/apple gpu|apple m|radeon|rtx|geforce|arc|m[1-9]/.test(gpu)) return "high";
    if (/swiftshader|llvmpipe|mali-4|adreno 3/.test(gpu)) return "eco";
    if (/intel(?!.*(iris|uhd|arc))/.test(gpu)) return "low";
    return "mid";
  } catch {
    return "mid";
  }
}

function effectivePixelRatio(quality) {
  return Math.min(window.devicePixelRatio || 1, quality.pixelRatio) * (quality.renderScale ?? 1);
}

function resolveQuality(requested) {
  if (requested && requested !== "auto" && QUALITY_TIERS[requested]) return requested;
  if (detectMobile()) return "low";
  return detectGpuTier();
}

function lowerQuality(current) {
  const index = QUALITY_ORDER.indexOf(current);
  return index > 0 ? QUALITY_ORDER[index - 1] : current;
}

function higherQuality(current) {
  const index = QUALITY_ORDER.indexOf(current);
  return index >= 0 && index < QUALITY_ORDER.length - 1 ? QUALITY_ORDER[index + 1] : current;
}

function asVector3(value) {
  return new THREE.Vector3(value[0], value[1], value[2]);
}

function getMount(input) {
  if (typeof input === "string") return document.querySelector(input);
  return input || null;
}

function createFallback(mount, message) {
  const fallback = document.createElement("div");
  fallback.className = "physic-hero-fallback";
  fallback.textContent = message;
  fallback.style.cssText = [
    "display:grid",
    "place-items:center",
    "width:100%",
    "height:100%",
    "min-height:360px",
    "background:#020203",
    "color:rgba(255,255,255,0.72)",
    "font:13px/1.4 ui-monospace, SFMono-Regular, Menlo, monospace",
    "letter-spacing:0.02em",
  ].join(";");
  mount.appendChild(fallback);
  return {
    start() {},
    stop() {},
    destroy() {
      fallback.remove();
    },
    setPreset() {},
    setQuality() {},
    setPalette() {},
    setDotMode() {},
    setView() {},
    setSpeed() {},
    setInteraction() {},
    setPointerEffect() {},
    setSeed() {},
    setTuning() {},
    warmVariant() {},
    exportRecipe() {
      return null;
    },
    exportRecipeUrl() {
      return "";
    },
    applyRecipe() {
      return null;
    },
    onStateChange() {
      return () => {};
    },
    presets: [],
    getState() {
      return { fallback: true, message };
    },
  };
}

function buildPostShader(quality) {
  return {
    uniforms: {
      tDiffuse: { value: null },
      uResolution: { value: new THREE.Vector2(1, 1) },
      uTime: { value: 0 },
      uDotSize: { value: quality.dotSize },
      uDotGap: { value: quality.dotGap },
      uDotRadius: { value: 0.72 },
      uDotMode: { value: DOT_MODES.round },
      uScanlines: { value: 0.4 },
      uBloom: { value: 0.55 },
      uVignette: { value: 0.78 },
      uChromatic: { value: 0.42 },
      uMouseEffect: { value: MOUSE_EFFECTS.glob },
      uMouseStrength: { value: 1 },
      uMouseRippleUv: { value: new THREE.Vector2(0.5, 0.5) },
      uMouseRippleAge: { value: 9 },
      uMouseRippleEnergy: { value: 0 },
      uPaletteB: { value: new THREE.Vector3(0.32, 0.58, 1.0) },
      uPaletteC: { value: new THREE.Vector3(0.9, 0.38, 1.0) },
      tSimulation: { value: null },
      uSimulationMix: { value: 1 },
    },
    vertexShader: VERTEX_SHADER,
    fragmentShader: buildPostFragment(quality),
  };
}

function createNeutralSimulationTexture() {
  const texture = new THREE.DataTexture(new Uint8Array([128, 128, 0, 0]), 1, 1, THREE.RGBAFormat);
  texture.needsUpdate = true;
  texture.name = "PhysicHero:neutral-simulation";
  return texture;
}

function createSimulationTarget(width, height) {
  const target = new THREE.WebGLRenderTarget(width, height, {
    minFilter: THREE.LinearFilter,
    magFilter: THREE.LinearFilter,
    format: THREE.RGBAFormat,
    type: THREE.UnsignedByteType,
    depthBuffer: false,
    stencilBuffer: false,
  });
  target.texture.name = "PhysicHero:feedback-simulation";
  return target;
}

function getSimulationSize(mount, quality) {
  const rect = mount.getBoundingClientRect();
  const dpr = effectivePixelRatio(quality);
  const width = clampRange(Math.floor(Math.max(1, rect.width || window.innerWidth) * dpr * SIMULATION_SCALE), MIN_SIMULATION_SIZE, MAX_SIMULATION_SIZE);
  const height = clampRange(Math.floor(Math.max(1, rect.height || window.innerHeight) * dpr * SIMULATION_SCALE), MIN_SIMULATION_SIZE, MAX_SIMULATION_SIZE);
  return { width, height };
}

function buildSimulationMaterial() {
  return new THREE.ShaderMaterial({
    uniforms: {
      tPrevSimulation: { value: null },
      uResolution: { value: new THREE.Vector2(1, 1) },
      uPointerUv: { value: new THREE.Vector2(0.5, 0.5) },
      uPointerEnergy: { value: 0 },
      uMouseEffect: { value: MOUSE_EFFECTS.glob },
      uMouseStrength: { value: 1 },
      uDelta: { value: 0.016 },
      uTime: { value: 0 },
      uSimMode: { value: SIM_MODES.wave },
    },
    vertexShader: VERTEX_SHADER,
    fragmentShader: SIMULATION_FRAGMENT,
    depthWrite: false,
    depthTest: false,
  });
}

function buildRaymarchMaterial(preset, quality, dynamics) {
  const dynamicUniforms = {};
  if (dynamics?.uniforms) {
    for (const [name, spec] of Object.entries(dynamics.uniforms)) {
      dynamicUniforms[name] = { value: spec.value };
    }
  }
  const material = new THREE.ShaderMaterial({
    uniforms: {
      ...dynamicUniforms,
      uTime: { value: 0 },
      uResolution: { value: new THREE.Vector2(1, 1) },
      uSpeed: { value: preset.speed },
      uGooeyness: { value: preset.gooeyness },
      uCameraDistance: { value: preset.cameraDistance },
      uCameraOrbit: { value: preset.cameraOrbit ?? 0 },
      uViewScale: { value: preset.viewScale ?? 1 },
      uExposure: { value: preset.exposure },
      uViewMode: { value: preset.viewMode ?? 0 },
      uMouseSpherePos: { value: new THREE.Vector3(0, 0, 0) },
      uMouseSphereRadius: { value: 0 },
      uMouseRippleOrigin: { value: new THREE.Vector3(0, 0, 0) },
      uMouseRippleAge: { value: 9 },
      uMouseRippleEnergy: { value: 0 },
      uMouseEffect: { value: MOUSE_EFFECTS.glob },
      uMouseStrength: { value: 1 },
      uPaletteA: { value: asVector3(preset.paletteA) },
      uPaletteB: { value: asVector3(preset.paletteB) },
      uPaletteC: { value: asVector3(preset.paletteC) },
      uLightDir: { value: asVector3(preset.lightDir ?? [-0.45, 0.78, 0.62]).normalize() },
      uSeed: { value: 0 },
      uWarp: { value: 0 },
      uTwist: { value: 0 },
      uFieldScale: { value: 1 },
      tSimulation: { value: null },
      uSimulationMix: { value: 0 },
    },
    vertexShader: VERTEX_SHADER,
    fragmentShader: getRaymarchFragment(preset, quality),
    depthWrite: false,
    depthTest: false,
  });
  material.name = `PhysicHero:${preset.id}:${quality.label}`;
  return material;
}

function setRendererSize(renderer, composer, material, postPass, mount, quality) {
  const rect = mount.getBoundingClientRect();
  const width = Math.max(1, Math.floor(rect.width || window.innerWidth));
  const height = Math.max(1, Math.floor(rect.height || window.innerHeight));
  const dpr = effectivePixelRatio(quality);
  renderer.setPixelRatio(dpr);
  renderer.setSize(width, height, false);
  composer.setSize(width, height);
  material.uniforms.uResolution.value.set(width * dpr, height * dpr);
  postPass.uniforms.uResolution.value.set(width * dpr, height * dpr);
}

export function createPhysicHero(options = {}) {
  const mount = getMount(options.mount);
  if (!mount) throw new Error("createPhysicHero requires a mount element or selector.");
  if (!window.WebGLRenderingContext) {
    return createFallback(mount, "WebGL is unavailable on this device.");
  }

  let preset = getPreset(options.preset || DEFAULT_PRESET);
  let qualityKey = resolveQuality(options.quality || "auto");
  let quality = QUALITY_TIERS[qualityKey];
  let destroyed = false;
  let running = false;
  let visible = true;
  let pageVisible = !document.hidden;
  let rafId = 0;
  let firstFrameRendered = false;
  let qualityLocked = options.quality && options.quality !== "auto";
  let recipeSeed = normalizeSeed(options.seed ?? `${preset.id}:${qualityKey}`);
  let activeDotMode = preset.dotMode;
  let motionSpeed = clampMotionSpeed(options.speed ?? options.motionSpeed ?? 1);
  let animationTime = 0;
  let currentInteraction = {
    effect: resolveMouseEffect(options.mouseEffect ?? options.interaction?.effect ?? "glob"),
    strength: clampRange(options.mouseStrength ?? options.interaction?.strength ?? 1, 0, 2),
  };
  let currentTuning = {
    seed: 0,
    warp: 0,
    twist: 0,
    fieldScale: 1,
  };
  let currentView = {
    cameraDistance: preset.cameraDistance,
    cameraOrbit: preset.cameraOrbit ?? 0,
    viewScale: preset.viewScale ?? 1,
    viewMode: preset.viewMode ?? 0,
  };
  const reducedMotion = options.reducedMotion ?? window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
  const stateCallbacks = new Set();

  const renderer = new THREE.WebGLRenderer({
    antialias: false,
    alpha: false,
    powerPreference: "high-performance",
  });
  renderer.setClearColor(0x020203, 1);
  if ("outputColorSpace" in renderer) renderer.outputColorSpace = THREE.SRGBColorSpace;
  renderer.domElement.className = "physic-hero-canvas";
  renderer.domElement.setAttribute("aria-hidden", "true");
  mount.appendChild(renderer.domElement);

  const scene = new THREE.Scene();
  const camera = new THREE.OrthographicCamera(-1, 1, 1, -1, 0, 1);
  const geometry = new THREE.PlaneGeometry(2, 2);
  let dynamics = typeof preset.dynamic === "function" ? preset.dynamic() : null;
  let material = buildRaymarchMaterial(preset, quality, dynamics);
  const quad = new THREE.Mesh(geometry, material);
  scene.add(quad);

  function activeSimMode() {
    return preset.simMode === "grayscott" ? SIM_MODES.grayscott : SIM_MODES.wave;
  }

  function effectiveEffect() {
    if (activeSimMode() === SIM_MODES.grayscott && currentInteraction.effect === MOUSE_EFFECTS.ripple) {
      return MOUSE_EFFECTS.bend;
    }
    return currentInteraction.effect;
  }

  const composer = new EffectComposer(renderer);
  const renderPass = new RenderPass(scene, camera);
  let postPass = new ShaderPass(buildPostShader(quality));
  const neutralSimulationTexture = createNeutralSimulationTexture();
  postPass.uniforms.tSimulation.value = neutralSimulationTexture;
  postPass.uniforms.uDotMode.value = DOT_MODES[preset.dotMode] ?? DOT_MODES.round;
  postPass.uniforms.uScanlines.value = preset.scanlines;
  postPass.uniforms.uBloom.value = preset.bloom;
  postPass.renderToScreen = true;
  composer.addPass(renderPass);
  composer.addPass(postPass);

  const simulationScene = new THREE.Scene();
  const simulationCamera = new THREE.OrthographicCamera(-1, 1, 1, -1, 0, 1);
  const simulationMaterial = buildSimulationMaterial();
  const simulationQuad = new THREE.Mesh(geometry, simulationMaterial);
  simulationScene.add(simulationQuad);
  let simulationTargetA = createSimulationTarget(1, 1);
  let simulationTargetB = createSimulationTarget(1, 1);
  let simulationReadTarget = simulationTargetA;
  let simulationWriteTarget = simulationTargetB;
  let simulationInitialized = false;

  let startTime = performance.now();
  let lastFrameTime = startTime;
  let fpsWindowStart = startTime;
  let fpsFrameCount = 0;
  let goodWindows = 0;
  const failedTiers = new Set();
  const pointer = {
    active: false,
    pressed: false,
    target: new THREE.Vector3(0, 0, 0),
    current: new THREE.Vector3(0, 0, 0),
    lastTarget: new THREE.Vector3(0, 0, 0),
    rippleOrigin: new THREE.Vector3(0, 0, 0),
    rippleUv: new THREE.Vector2(0.5, 0.5),
    uv: new THREE.Vector2(0.5, 0.5),
    rippleAge: 9,
    rippleEnergy: 0,
    rippleImpulse: 0,
    lastImpulseAt: 0,
    hasTarget: false,
    radius: 0,
  };

  function getState() {
    return {
      preset: preset.id,
      quality: qualityKey,
      running,
      visible,
      reducedMotion,
      pixelRatio: effectivePixelRatio(quality),
      viewMode: currentView.viewMode,
      viewScale: currentView.viewScale,
      dotMode: activeDotMode,
      seed: recipeSeed,
      motionSpeed,
      interaction: { ...currentInteraction },
      tuning: { ...currentTuning },
      shaderCacheSize: raymarchFragmentCache.size,
      simulation: {
        width: simulationTargetA.width,
        height: simulationTargetA.height,
        initialized: simulationInitialized,
        mode: preset.simMode === "grayscott" ? "grayscott" : "wave",
      },
      dynamic: Boolean(dynamics),
    };
  }

  function notify(reason) {
    const snapshot = { ...getState(), reason };
    stateCallbacks.forEach((callback) => {
      try {
        callback(snapshot);
      } catch (error) {
        console.error("PhysicHeroMaker state callback failed", error);
      }
    });
    try {
      options.onStateChange?.(snapshot);
    } catch (error) {
      console.error("PhysicHeroMaker onStateChange failed", error);
    }
  }

  function applyPresetUniforms() {
    currentView = {
      cameraDistance: preset.cameraDistance,
      cameraOrbit: preset.cameraOrbit ?? 0,
      viewScale: preset.viewScale ?? 1,
      viewMode: preset.viewMode ?? 0,
    };
    material.uniforms.uSpeed.value = preset.speed;
    material.uniforms.uGooeyness.value = preset.gooeyness;
    material.uniforms.uCameraDistance.value = currentView.cameraDistance;
    material.uniforms.uCameraOrbit.value = currentView.cameraOrbit;
    material.uniforms.uViewScale.value = currentView.viewScale;
    material.uniforms.uExposure.value = preset.exposure;
    material.uniforms.uViewMode.value = currentView.viewMode;
    material.uniforms.uPaletteA.value.copy(asVector3(preset.paletteA));
    material.uniforms.uPaletteB.value.copy(asVector3(preset.paletteB));
    material.uniforms.uPaletteC.value.copy(asVector3(preset.paletteC));
    material.uniforms.uLightDir.value.copy(asVector3(preset.lightDir ?? [-0.45, 0.78, 0.62]).normalize());
    material.uniforms.uSeed.value = currentTuning.seed;
    material.uniforms.uWarp.value = currentTuning.warp;
    material.uniforms.uTwist.value = currentTuning.twist;
    material.uniforms.uFieldScale.value = currentTuning.fieldScale;
    material.uniforms.uMouseEffect.value = effectiveEffect();
    material.uniforms.uMouseStrength.value = currentInteraction.strength;
    material.uniforms.tSimulation.value = neutralSimulationTexture;
    material.uniforms.uSimulationMix.value = 0;
    postPass.uniforms.uDotMode.value = DOT_MODES[preset.dotMode] ?? DOT_MODES.round;
    activeDotMode = preset.dotMode;
    postPass.uniforms.uScanlines.value = preset.scanlines;
    postPass.uniforms.uBloom.value = preset.bloom;
    postPass.uniforms.uMouseEffect.value = effectiveEffect();
    postPass.uniforms.uMouseStrength.value = currentInteraction.strength;
    postPass.uniforms.uPaletteB.value.copy(asVector3(preset.paletteB));
    postPass.uniforms.uPaletteC.value.copy(asVector3(preset.paletteC));
    postPass.uniforms.tSimulation.value = simulationInitialized ? simulationReadTarget.texture : neutralSimulationTexture;
    postPass.uniforms.uSimulationMix.value = 1;
  }

  function rebuildShaders(reason) {
    dynamics = typeof preset.dynamic === "function" ? preset.dynamic() : null;
    const oldMaterial = material;
    material = buildRaymarchMaterial(preset, quality, dynamics);
    quad.material = material;
    oldMaterial.dispose();

    const oldPost = postPass;
    composer.removePass(oldPost);
    oldPost.material.dispose();
    postPass = new ShaderPass(buildPostShader(quality));
    postPass.uniforms.tSimulation.value = simulationInitialized ? simulationReadTarget.texture : neutralSimulationTexture;
    postPass.renderToScreen = true;
    composer.addPass(postPass);
    applyPresetUniforms();
    setRendererSize(renderer, composer, material, postPass, mount, quality);
    renderer.compile(scene, camera);
    notify(reason);
  }

  function resize() {
    if (destroyed) return;
    setRendererSize(renderer, composer, material, postPass, mount, quality);
    resizeSimulationTargets();
  }

  function resizeSimulationTargets() {
    const size = getSimulationSize(mount, quality);
    if (simulationTargetA.width === size.width && simulationTargetA.height === size.height) {
      simulationMaterial.uniforms.uResolution.value.set(size.width, size.height);
      return;
    }
    simulationTargetA.dispose();
    simulationTargetB.dispose();
    simulationTargetA = createSimulationTarget(size.width, size.height);
    simulationTargetB = createSimulationTarget(size.width, size.height);
    simulationReadTarget = simulationTargetA;
    simulationWriteTarget = simulationTargetB;
    simulationInitialized = false;
    simulationMaterial.uniforms.uResolution.value.set(size.width, size.height);
    postPass.uniforms.tSimulation.value = neutralSimulationTexture;
  }

  function resetRippleFeedback() {
    pointer.rippleAge = 9;
    pointer.rippleEnergy = 0;
    pointer.rippleImpulse = 0;
    simulationInitialized = false;
    simulationMaterial.uniforms.tPrevSimulation.value = neutralSimulationTexture;
    simulationMaterial.uniforms.uPointerEnergy.value = 0;
    postPass.uniforms.tSimulation.value = neutralSimulationTexture;
  }

  function stepSimulation(dt, elapsed) {
    const mode = activeSimMode();
    simulationMaterial.uniforms.tPrevSimulation.value = simulationInitialized ? simulationReadTarget.texture : neutralSimulationTexture;
    simulationMaterial.uniforms.uDelta.value = dt;
    simulationMaterial.uniforms.uTime.value = elapsed;
    simulationMaterial.uniforms.uSimMode.value = mode;
    if (mode === SIM_MODES.grayscott) {
      simulationMaterial.uniforms.uPointerUv.value.copy(pointer.uv);
      simulationMaterial.uniforms.uPointerEnergy.value = pointer.active ? (pointer.pressed ? 1 : 0.4) : 0;
    } else {
      simulationMaterial.uniforms.uPointerUv.value.copy(pointer.rippleUv);
      simulationMaterial.uniforms.uPointerEnergy.value = effectiveEffect() === MOUSE_EFFECTS.ripple ? pointer.rippleImpulse : 0;
    }
    simulationMaterial.uniforms.uMouseEffect.value = effectiveEffect();
    simulationMaterial.uniforms.uMouseStrength.value = currentInteraction.strength;

    const previousTarget = renderer.getRenderTarget();
    renderer.setRenderTarget(simulationWriteTarget);
    renderer.render(simulationScene, simulationCamera);
    renderer.setRenderTarget(previousTarget);

    const previousRead = simulationReadTarget;
    simulationReadTarget = simulationWriteTarget;
    simulationWriteTarget = previousRead;
    simulationInitialized = true;
    if (mode === SIM_MODES.grayscott) {
      material.uniforms.tSimulation.value = simulationReadTarget.texture;
      material.uniforms.uSimulationMix.value = 1;
      postPass.uniforms.tSimulation.value = neutralSimulationTexture;
    } else {
      postPass.uniforms.tSimulation.value = simulationReadTarget.texture;
    }
    pointer.rippleImpulse = 0;
  }

  let resizeTimer = 0;
  function scheduleResize() {
    window.clearTimeout(resizeTimer);
    resizeTimer = window.setTimeout(resize, 80);
  }

  function updatePointer(event) {
    if (destroyed) return;
    const point = event.touches?.[0] || event;
    const rect = mount.getBoundingClientRect();
    const localX = (point.clientX - rect.left) / Math.max(rect.width, 1);
    const localY = (point.clientY - rect.top) / Math.max(rect.height, 1);
    const aspect = Math.max(rect.width, 1) / Math.max(rect.height, 1);
    pointer.active = true;
    pointer.target.set((localX * 2 - 1) * aspect * 2.05, -(localY * 2 - 1) * 1.58, 0);
    pointer.uv.set(clamp01(localX), clamp01(1 - localY));
    const now = performance.now();
    const targetDelta = pointer.hasTarget ? pointer.target.distanceTo(pointer.lastTarget) : 0.24;
    const pressImpulse = pointer.pressed && now - pointer.lastImpulseAt > 85;
    const hoverImpulse = targetDelta > 0.12 && now - pointer.lastImpulseAt > 380;
    const firstImpulse = !pointer.hasTarget || now - pointer.lastImpulseAt > 1100;
    if (effectiveEffect() === MOUSE_EFFECTS.ripple && (pressImpulse || hoverImpulse || firstImpulse)) {
      pointer.rippleOrigin.copy(pointer.target);
      pointer.rippleUv.set(clamp01(localX), clamp01(1 - localY));
      pointer.rippleAge = 0;
      const hoverEnergy = 0.24 + Math.min(targetDelta, 0.3) * 0.95;
      pointer.rippleEnergy = clampRange(pointer.pressed ? 1.1 : hoverEnergy, 0.2, 1.3);
      pointer.rippleImpulse = Math.max(pointer.rippleImpulse, pointer.rippleEnergy);
      pointer.lastImpulseAt = now;
    }
    pointer.lastTarget.copy(pointer.target);
    pointer.hasTarget = true;
  }

  function pointerLeave() {
    pointer.active = false;
    pointer.pressed = false;
  }

  function renderFrame(now) {
    if (destroyed) return;
    const dt = Math.min(0.05, Math.max(0.001, (now - lastFrameTime) / 1000));
    lastFrameTime = now;
    if (!reducedMotion) animationTime += dt * motionSpeed;
    const elapsed = reducedMotion ? 0 : animationTime;

    pointer.current.lerp(pointer.target, 1 - Math.pow(0.001, dt));
    const targetRadius = pointer.active ? (pointer.pressed ? preset.clickRadius : preset.mouseRadius) : 0;
    pointer.radius += (targetRadius - pointer.radius) * (1 - Math.pow(0.002, dt));
    pointer.rippleAge = Math.min(9, pointer.rippleAge + dt * Math.max(0.05, motionSpeed));
    pointer.rippleEnergy += (0 - pointer.rippleEnergy) * (1 - Math.pow(0.045, dt));

    if (dynamics && (!reducedMotion || !firstFrameRendered)) {
      dynamics.tick(dt, motionSpeed * preset.speed);
    }

    if (activeSimMode() === SIM_MODES.grayscott) {
      const gsSteps = (quality.detail ?? 2) >= 2 ? GRAYSCOTT_STEPS_PER_FRAME : 2;
      for (let step = 0; step < gsSteps; step += 1) {
        stepSimulation(dt, elapsed);
      }
    } else if (effectiveEffect() === MOUSE_EFFECTS.ripple || simulationInitialized) {
      stepSimulation(dt, elapsed);
    } else {
      postPass.uniforms.tSimulation.value = neutralSimulationTexture;
    }

    material.uniforms.uTime.value = elapsed;
    material.uniforms.uMouseEffect.value = effectiveEffect();
    material.uniforms.uMouseStrength.value = currentInteraction.strength;
    material.uniforms.uMouseSpherePos.value.copy(pointer.current);
    material.uniforms.uMouseSphereRadius.value = pointer.radius;
    material.uniforms.uMouseRippleOrigin.value.copy(pointer.rippleOrigin);
    material.uniforms.uMouseRippleAge.value = pointer.rippleAge;
    material.uniforms.uMouseRippleEnergy.value = pointer.rippleEnergy;
    postPass.uniforms.uMouseEffect.value = effectiveEffect();
    postPass.uniforms.uMouseStrength.value = currentInteraction.strength;
    postPass.uniforms.uMouseRippleUv.value.copy(pointer.rippleUv);
    postPass.uniforms.uMouseRippleAge.value = pointer.rippleAge;
    postPass.uniforms.uMouseRippleEnergy.value = pointer.rippleEnergy;
    postPass.uniforms.uTime.value = elapsed;
    composer.render();

    if (!firstFrameRendered) {
      firstFrameRendered = true;
      try {
        options.onReady?.(getState());
      } catch (error) {
        console.error("PhysicHeroMaker onReady failed", error);
      }
    }

    fpsFrameCount += 1;
    if (!qualityLocked && now - fpsWindowStart > 2400) {
      const fps = (fpsFrameCount * 1000) / (now - fpsWindowStart);
      fpsFrameCount = 0;
      fpsWindowStart = now;
      const lowerTier = lowerQuality(qualityKey);
      const higherTier = higherQuality(qualityKey);
      if (fps < quality.fpsFloor && lowerTier !== qualityKey) {
        // Remember tiers that failed so the upgrade path never bounces back
        // into a tier this device already could not hold.
        failedTiers.add(qualityKey);
        goodWindows = 0;
        qualityKey = lowerTier;
        quality = QUALITY_TIERS[qualityKey];
        rebuildShaders("fps-downgrade");
        resize();
      } else if (fps > quality.fpsCeiling && higherTier !== qualityKey && !failedTiers.has(higherTier)) {
        goodWindows += 1;
        if (goodWindows >= 2) {
          goodWindows = 0;
          qualityKey = higherTier;
          quality = QUALITY_TIERS[qualityKey];
          rebuildShaders("fps-upgrade");
          resize();
        }
      } else {
        goodWindows = 0;
      }
    }

    if (running && pageVisible && visible && !reducedMotion) {
      rafId = window.requestAnimationFrame(renderFrame);
    }
  }

  function start() {
    if (destroyed || running) return;
    running = true;
    lastFrameTime = performance.now();
    if (reducedMotion) {
      renderFrame(lastFrameTime);
      notify("reduced-motion-static-frame");
      return;
    }
    rafId = window.requestAnimationFrame(renderFrame);
    notify("start");
  }

  function stop() {
    if (!running) return;
    running = false;
    window.cancelAnimationFrame(rafId);
    notify("stop");
  }

  function maybeResume() {
    if (!destroyed && running && pageVisible && visible && !reducedMotion) {
      window.cancelAnimationFrame(rafId);
      rafId = window.requestAnimationFrame(renderFrame);
    }
  }

  function setPreset(name) {
    const next = PHYSIC_HERO_PRESETS[name] ? PHYSIC_HERO_PRESETS[name] : getPreset(DEFAULT_PRESET);
  if (next.id === preset.id) return;
  preset = next;
  rebuildShaders("preset");
  resetRippleFeedback();
  maybeResume();
}

  function setQuality(name, { lock = true } = {}) {
    if (!QUALITY_TIERS[name] || name === qualityKey) return;
    qualityLocked = lock;
  qualityKey = name;
  quality = QUALITY_TIERS[qualityKey];
  rebuildShaders("quality");
  resetRippleFeedback();
  maybeResume();
}

  function setPalette(palette) {
    if (palette.a) material.uniforms.uPaletteA.value.copy(asVector3(palette.a));
    if (palette.b) {
      material.uniforms.uPaletteB.value.copy(asVector3(palette.b));
      postPass.uniforms.uPaletteB.value.copy(asVector3(palette.b));
    }
    if (palette.c) {
      material.uniforms.uPaletteC.value.copy(asVector3(palette.c));
      postPass.uniforms.uPaletteC.value.copy(asVector3(palette.c));
    }
    notify("palette");
  }

  function setDotMode(mode) {
    if (!(mode in DOT_MODES)) return;
    activeDotMode = mode;
    postPass.uniforms.uDotMode.value = DOT_MODES[mode];
    notify("dot-mode");
  }

  function setView(view = {}) {
    currentView = {
      cameraDistance: view.cameraDistance ?? currentView.cameraDistance,
      cameraOrbit: view.cameraOrbit ?? currentView.cameraOrbit,
      viewScale: view.viewScale ?? currentView.viewScale,
      viewMode: view.viewMode ?? currentView.viewMode,
    };
    material.uniforms.uCameraDistance.value = currentView.cameraDistance;
    material.uniforms.uCameraOrbit.value = currentView.cameraOrbit;
    material.uniforms.uViewScale.value = currentView.viewScale;
    material.uniforms.uViewMode.value = currentView.viewMode;
    notify("view");
  }

  function setSpeed(speed) {
    motionSpeed = clampMotionSpeed(speed);
    notify("speed");
  }

  function setInteraction(interaction = {}) {
    const previousEffect = currentInteraction.effect;
    currentInteraction = {
      effect: resolveMouseEffect(interaction.effect ?? currentInteraction.effect),
      strength: clampRange(interaction.strength ?? currentInteraction.strength, 0, 2),
    };
    material.uniforms.uMouseEffect.value = effectiveEffect();
    material.uniforms.uMouseStrength.value = currentInteraction.strength;
    postPass.uniforms.uMouseEffect.value = effectiveEffect();
    postPass.uniforms.uMouseStrength.value = currentInteraction.strength;
    if (activeSimMode() !== SIM_MODES.grayscott
      && (previousEffect !== currentInteraction.effect || currentInteraction.effect !== MOUSE_EFFECTS.ripple)) {
      resetRippleFeedback();
    }
    if (currentInteraction.effect === MOUSE_EFFECTS.ripple && previousEffect !== currentInteraction.effect) {
      pointer.rippleOrigin.copy(pointer.active ? pointer.target : pointer.current);
      pointer.lastImpulseAt = performance.now();
    }
    notify("interaction");
  }

  function setPointerEffect(effect, strength = currentInteraction.strength) {
    setInteraction({ effect, strength });
  }

  function setSeed(seed) {
    recipeSeed = normalizeSeed(seed);
    notify("seed");
    return recipeSeed;
  }

  function setTuning(tuning = {}) {
    currentTuning = {
      seed: clamp01(tuning.seed ?? currentTuning.seed),
      warp: clamp01(tuning.warp ?? currentTuning.warp),
      twist: Math.max(-1, Math.min(1, tuning.twist ?? currentTuning.twist)),
      fieldScale: Math.max(0.4, Math.min(2.6, tuning.fieldScale ?? currentTuning.fieldScale)),
    };
    material.uniforms.uSeed.value = currentTuning.seed;
    material.uniforms.uWarp.value = currentTuning.warp;
    material.uniforms.uTwist.value = currentTuning.twist;
    material.uniforms.uFieldScale.value = currentTuning.fieldScale;
    notify("tuning");
  }

  function warmVariant(name, requestedQuality = qualityKey) {
    const warmPreset = PHYSIC_HERO_PRESETS[name] ? PHYSIC_HERO_PRESETS[name] : preset;
    const warmQualityKey = QUALITY_TIERS[requestedQuality] ? requestedQuality : qualityKey;
    const warmQuality = QUALITY_TIERS[warmQualityKey];
    getRaymarchFragment(warmPreset, warmQuality);
    notify("warm-variant");
  }

  function exportRecipe() {
    return {
      v: RECIPE_VERSION,
      seed: recipeSeed,
      preset: preset.id,
      quality: qualityLocked ? qualityKey : "auto",
      dots: activeDotMode,
      palette: {
        a: material.uniforms.uPaletteA.value.toArray(),
        b: material.uniforms.uPaletteB.value.toArray(),
        c: material.uniforms.uPaletteC.value.toArray(),
      },
      view: {
        mode: currentView.viewMode,
        scale: currentView.viewScale,
        distance: currentView.cameraDistance,
        orbit: currentView.cameraOrbit,
      },
      tuning: { ...currentTuning },
      motion: {
        speed: motionSpeed,
        pointer: mouseEffectName(currentInteraction.effect),
        strength: currentInteraction.strength,
      },
      // Advisory extras — normalizeRecipe drops these on import.
      performance: {
        resolvedQuality: qualityKey,
        pixelRatio: effectivePixelRatio(quality),
        renderScale: quality.renderScale ?? 1,
        detail: quality.detail ?? 2,
        marchSteps: quality.marchSteps,
        aoSteps: quality.aoSteps,
        shadowSteps: quality.shadowSteps,
        shaderCacheSize: raymarchFragmentCache.size,
      },
    };
  }

  function exportRecipeUrl() {
    return encodeRecipe(exportRecipe());
  }

  function applyRecipe(input) {
    const recipe = typeof input === "string" ? decodeRecipe(input) : input ? normalizeRecipe(input) : null;
    if (!recipe) return null;
    if (recipe.quality === "auto") {
      qualityLocked = false;
      setQuality(resolveQuality("auto"), { lock: false });
    } else {
      setQuality(recipe.quality);
    }
    setSeed(recipe.seed);
    setPreset(recipe.preset);
    setDotMode(recipe.dots);
    setPalette(recipe.palette);
    setView({
      viewMode: recipe.view.mode,
      viewScale: recipe.view.scale,
      cameraDistance: recipe.view.distance,
      cameraOrbit: recipe.view.orbit,
    });
    setTuning(recipe.tuning);
    setSpeed(recipe.motion.speed);
    setInteraction({ effect: recipe.motion.pointer, strength: recipe.motion.strength });
    notify("recipe");
    return recipe;
  }

  function destroy() {
    if (destroyed) return;
    destroyed = true;
    stop();
    window.clearTimeout(resizeTimer);
    window.removeEventListener("resize", scheduleResize);
    document.removeEventListener("visibilitychange", onVisibilityChange);
    mount.removeEventListener("pointermove", updatePointer);
    mount.removeEventListener("pointerdown", onPointerDown);
    mount.removeEventListener("pointerup", onPointerUp);
    mount.removeEventListener("pointercancel", pointerLeave);
    mount.removeEventListener("pointerleave", pointerLeave);
    resizeObserver?.disconnect();
    visibilityObserver?.disconnect();
    composer.dispose();
    material.dispose();
    postPass.material.dispose();
    simulationMaterial.dispose();
    simulationTargetA.dispose();
    simulationTargetB.dispose();
    neutralSimulationTexture.dispose();
    geometry.dispose();
    renderer.dispose();
    renderer.forceContextLoss?.();
    renderer.domElement.remove();
    stateCallbacks.clear();
  }

  function onVisibilityChange() {
    pageVisible = !document.hidden;
    if (!pageVisible) {
      window.cancelAnimationFrame(rafId);
    } else {
      maybeResume();
    }
  }

  function onPointerDown(event) {
    pointer.pressed = true;
    updatePointer(event);
  }

  function onPointerUp() {
    pointer.pressed = false;
  }

  window.addEventListener("resize", scheduleResize, { passive: true });
  document.addEventListener("visibilitychange", onVisibilityChange);
  mount.addEventListener("pointermove", updatePointer, { passive: true });
  mount.addEventListener("pointerdown", onPointerDown, { passive: true });
  mount.addEventListener("pointerup", onPointerUp, { passive: true });
  mount.addEventListener("pointercancel", pointerLeave, { passive: true });
  mount.addEventListener("pointerleave", pointerLeave, { passive: true });

  const resizeObserver = "ResizeObserver" in window ? new ResizeObserver(scheduleResize) : null;
  resizeObserver?.observe(mount);

  const visibilityObserver = "IntersectionObserver" in window
    ? new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting;
      if (!visible) {
        window.cancelAnimationFrame(rafId);
      } else {
        maybeResume();
      }
      notify(visible ? "visible" : "hidden");
    }, { threshold: [0, 0.01, 0.5] })
    : null;
  visibilityObserver?.observe(mount);

  resize();
  applyPresetUniforms();
  if (options.recipe) applyRecipe(options.recipe);
  renderer.compile(scene, camera);
  composer.render();

  if (options.autostart !== false) start();

  return {
    start,
    stop,
    destroy,
    setPreset,
    setQuality,
    setPalette,
    setDotMode,
    setView,
    setSpeed,
    setInteraction,
    setPointerEffect,
    setSeed,
    setTuning,
    warmVariant,
    exportRecipe,
    exportRecipeUrl,
    applyRecipe,
    getState,
    onStateChange(callback) {
      stateCallbacks.add(callback);
      return () => stateCallbacks.delete(callback);
    },
    presets: listPresets(),
  };
}

export { DOT_MODES, QUALITY_TIERS, PHYSIC_HERO_PRESETS, listPresets };
