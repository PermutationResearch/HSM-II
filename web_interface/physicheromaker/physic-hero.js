// PhysicHero standalone engine — zero dependencies, raw WebGL.
// Same GLSL, same recipes, same presets as the three.js workbench engine,
// but the whole pipeline (sim ping-pong -> raymarch -> CRT post) is ~500
// lines of WebGL state handled directly. Ships as ESM and registers the
// <physic-hero> custom element.
//
//   <script type="module" src="./physic-hero.js"></script>
//   <physic-hero preset="gyroidField" seed="launch-day" palette="aurora"></physic-hero>
//
// or from JS:
//
//   import { createStandalonePhysicHero } from "./physic-hero.js";
//   const hero = createStandalonePhysicHero({ mount: "#hero", recipe });

import {
  DOT_MODES,
  PHYSIC_HERO_PRESETS,
  QUALITY_TIERS,
  getPreset,
  listPresets,
} from "./presets.js";
import {
  RAW_VERTEX_SHADER,
  SIM_MODES,
  SIMULATION_FRAGMENT,
  buildPostFragment,
  buildRaymarchFragment,
} from "./shader-templates.js";
import { RECIPE_VERSION, decodeRecipe, encodeRecipe, normalizeRecipe } from "./recipe.js";
import { PALETTES, VIEWS } from "./data.js";

const DEFAULT_PRESET = "metaballs";
const QUALITY_ORDER = ["eco", "low", "mid", "high"];
const SIMULATION_SCALE = 0.5;
const MIN_SIMULATION_SIZE = 96;
const MAX_SIMULATION_SIZE = 768;
const GRAYSCOTT_STEPS_PER_FRAME = 4;

export const MOUSE_EFFECTS = {
  glob: 0,
  bend: 1,
  ripple: 2,
  orbit: 3,
  repel: 4,
  spark: 5,
};

function clamp(value, min, max) {
  return Math.max(min, Math.min(max, Number(value)));
}

function clamp01(value) {
  return clamp(value, 0, 1);
}

function resolveMouseEffect(effect) {
  if (typeof effect === "number") return clamp(Math.round(effect), 0, 5);
  return MOUSE_EFFECTS[effect] ?? MOUSE_EFFECTS.bend;
}

function mouseEffectName(id) {
  const match = Object.entries(MOUSE_EFFECTS).find(([, value]) => value === id);
  return match ? match[0] : "bend";
}

function detectMobile() {
  return /Android|iPhone|iPad|iPod|webOS|BlackBerry|IEMobile|Opera Mini/i.test(navigator.userAgent)
    || (navigator.maxTouchPoints > 1 && window.innerWidth < 1024);
}

function detectGpuTier(gl) {
  try {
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

function compileShader(gl, type, source) {
  const shader = gl.createShader(type);
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(shader);
    gl.deleteShader(shader);
    throw new Error(`PhysicHero shader compile failed: ${log}`);
  }
  return shader;
}

function createProgram(gl, fragmentSource) {
  const program = gl.createProgram();
  const vertex = compileShader(gl, gl.VERTEX_SHADER, RAW_VERTEX_SHADER);
  const fragment = compileShader(gl, gl.FRAGMENT_SHADER, fragmentSource);
  gl.attachShader(program, vertex);
  gl.attachShader(program, fragment);
  gl.bindAttribLocation(program, 0, "aPosition");
  gl.linkProgram(program);
  gl.deleteShader(vertex);
  gl.deleteShader(fragment);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(program);
    gl.deleteProgram(program);
    throw new Error(`PhysicHero program link failed: ${log}`);
  }
  return program;
}

function uniformLocator(gl, program) {
  const cache = new Map();
  return (name) => {
    if (!cache.has(name)) {
      cache.set(name, gl.getUniformLocation(program, name) ?? gl.getUniformLocation(program, `${name}[0]`));
    }
    return cache.get(name);
  };
}

function createTexture(gl, width, height, pixels = null) {
  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  return texture;
}

function createTarget(gl, width, height) {
  const texture = createTexture(gl, width, height);
  const framebuffer = gl.createFramebuffer();
  gl.bindFramebuffer(gl.FRAMEBUFFER, framebuffer);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0);
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  return { texture, framebuffer, width, height };
}

function destroyTarget(gl, target) {
  if (!target) return;
  gl.deleteTexture(target.texture);
  gl.deleteFramebuffer(target.framebuffer);
}

function createFallback(mount, message) {
  const fallback = document.createElement("div");
  fallback.className = "physic-hero-fallback";
  fallback.textContent = message;
  fallback.style.cssText = "display:grid;place-items:center;width:100%;height:100%;min-height:240px;background:#020203;color:rgba(255,255,255,0.72);font:13px/1.4 ui-monospace,Menlo,monospace;";
  mount.appendChild(fallback);
  const noop = () => {};
  return {
    start: noop,
    stop: noop,
    destroy() {
      fallback.remove();
    },
    setPreset: noop,
    setQuality: noop,
    setPalette: noop,
    setDotMode: noop,
    setView: noop,
    setSpeed: noop,
    setInteraction: noop,
    setPointerEffect: noop,
    setSeed: noop,
    setTuning: noop,
    applyRecipe: () => null,
    exportRecipe: () => null,
    exportRecipeUrl: () => "",
    onStateChange: () => noop,
    presets: [],
    getState: () => ({ fallback: true, message }),
  };
}

export function createStandalonePhysicHero(options = {}) {
  const mount = typeof options.mount === "string" ? document.querySelector(options.mount) : options.mount;
  if (!mount) throw new Error("createStandalonePhysicHero requires a mount element or selector.");

  const canvas = document.createElement("canvas");
  canvas.className = "physic-hero-canvas";
  canvas.setAttribute("aria-hidden", "true");
  canvas.style.cssText = "position:absolute;inset:0;width:100%;height:100%;display:block;";
  const gl = canvas.getContext("webgl2", { antialias: false, alpha: false, powerPreference: "high-performance" })
    || canvas.getContext("webgl", { antialias: false, alpha: false, powerPreference: "high-performance" });
  if (!gl) {
    return createFallback(mount, "WebGL is unavailable on this device.");
  }
  if (getComputedStyle(mount).position === "static") {
    mount.style.position = "relative";
  }
  mount.appendChild(canvas);

  let preset = getPreset(options.preset || DEFAULT_PRESET);
  let qualityKey = options.quality && options.quality !== "auto" && QUALITY_TIERS[options.quality]
    ? options.quality
    : (detectMobile() ? "low" : detectGpuTier(gl));
  let quality = QUALITY_TIERS[qualityKey];
  let qualityLocked = Boolean(options.quality && options.quality !== "auto");
  let destroyed = false;
  let running = false;
  let visible = true;
  let pageVisible = !document.hidden;
  let rafId = 0;
  let animationTime = 0;
  let motionSpeed = clamp(Number.isFinite(Number(options.speed)) ? Number(options.speed) : 1, 0, 3);
  let recipeSeed = String(options.seed ?? preset.id);
  let activeDotMode = preset.dotMode;
  let dynamics = typeof preset.dynamic === "function" ? preset.dynamic() : null;
  let currentInteraction = {
    effect: resolveMouseEffect(options.interaction?.effect ?? options.pointer ?? "bend"),
    strength: clamp(options.interaction?.strength ?? options.pointerStrength ?? 1, 0, 2),
  };
  let currentTuning = { seed: 0, warp: 0, twist: 0, fieldScale: 1 };
  let currentView = {
    cameraDistance: preset.cameraDistance,
    cameraOrbit: preset.cameraOrbit ?? 0,
    viewScale: preset.viewScale ?? 1,
    viewMode: preset.viewMode ?? 0,
  };
  let currentPalette = {
    a: [...preset.paletteA],
    b: [...preset.paletteB],
    c: [...preset.paletteC],
  };
  const reducedMotion = options.reducedMotion ?? window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
  const stateCallbacks = new Set();

  const quadBuffer = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, quadBuffer);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);

  const neutralSimTexture = createTexture(gl, 1, 1, new Uint8Array([128, 128, 0, 0]));

  let raymarchProgram = null;
  let raymarchLocate = null;
  let postProgram = null;
  let postLocate = null;
  const simProgram = createProgram(gl, SIMULATION_FRAGMENT);
  const simLocate = uniformLocator(gl, simProgram);

  let sceneTarget = null;
  let simTargetA = null;
  let simTargetB = null;
  let simRead = null;
  let simWrite = null;
  let simInitialized = false;
  let width = 1;
  let height = 1;
  let dpr = 1;

  const pointer = {
    active: false,
    pressed: false,
    target: [0, 0, 0],
    current: [0, 0, 0],
    lastTarget: [0, 0, 0],
    uv: [0.5, 0.5],
    rippleUv: [0.5, 0.5],
    rippleAge: 9,
    rippleEnergy: 0,
    rippleImpulse: 0,
    lastImpulseAt: 0,
    hasTarget: false,
    radius: 0,
  };

  let lastFrameTime = performance.now();
  let fpsWindowStart = lastFrameTime;
  let fpsFrameCount = 0;
  let goodWindows = 0;
  const failedTiers = new Set();
  let firstFrameRendered = false;

  function activeSimMode() {
    return preset.simMode === "grayscott" ? SIM_MODES.grayscott : SIM_MODES.wave;
  }

  function effectiveEffect() {
    if (activeSimMode() === SIM_MODES.grayscott && currentInteraction.effect === MOUSE_EFFECTS.ripple) {
      return MOUSE_EFFECTS.bend;
    }
    return currentInteraction.effect;
  }

  function rebuildPrograms() {
    if (raymarchProgram) gl.deleteProgram(raymarchProgram);
    if (postProgram) gl.deleteProgram(postProgram);
    raymarchProgram = createProgram(gl, buildRaymarchFragment(preset, quality));
    raymarchLocate = uniformLocator(gl, raymarchProgram);
    postProgram = createProgram(gl, buildPostFragment(quality));
    postLocate = uniformLocator(gl, postProgram);
  }

  function drawQuad() {
    gl.bindBuffer(gl.ARRAY_BUFFER, quadBuffer);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }

  function resize() {
    if (destroyed) return;
    const rect = mount.getBoundingClientRect();
    const cssWidth = Math.max(1, Math.floor(rect.width || window.innerWidth));
    const cssHeight = Math.max(1, Math.floor(rect.height || window.innerHeight));
    dpr = Math.min(window.devicePixelRatio || 1, quality.pixelRatio) * (quality.renderScale ?? 1);
    width = Math.max(1, Math.floor(cssWidth * dpr));
    height = Math.max(1, Math.floor(cssHeight * dpr));
    canvas.width = width;
    canvas.height = height;
    destroyTarget(gl, sceneTarget);
    sceneTarget = createTarget(gl, width, height);
    const simWidth = clamp(Math.floor(cssWidth * dpr * SIMULATION_SCALE), MIN_SIMULATION_SIZE, MAX_SIMULATION_SIZE);
    const simHeight = clamp(Math.floor(cssHeight * dpr * SIMULATION_SCALE), MIN_SIMULATION_SIZE, MAX_SIMULATION_SIZE);
    if (!simTargetA || simTargetA.width !== simWidth || simTargetA.height !== simHeight) {
      destroyTarget(gl, simTargetA);
      destroyTarget(gl, simTargetB);
      simTargetA = createTarget(gl, simWidth, simHeight);
      simTargetB = createTarget(gl, simWidth, simHeight);
      simRead = simTargetA;
      simWrite = simTargetB;
      simInitialized = false;
    }
  }

  function stepSimulation(dt, elapsed) {
    const mode = activeSimMode();
    gl.useProgram(simProgram);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, simInitialized ? simRead.texture : neutralSimTexture);
    gl.uniform1i(simLocate("tPrevSimulation"), 0);
    gl.uniform2f(simLocate("uResolution"), simWrite.width, simWrite.height);
    gl.uniform1f(simLocate("uDelta"), dt);
    gl.uniform1f(simLocate("uTime"), elapsed);
    gl.uniform1i(simLocate("uSimMode"), mode);
    gl.uniform1i(simLocate("uMouseEffect"), effectiveEffect());
    gl.uniform1f(simLocate("uMouseStrength"), currentInteraction.strength);
    if (mode === SIM_MODES.grayscott) {
      gl.uniform2f(simLocate("uPointerUv"), pointer.uv[0], pointer.uv[1]);
      gl.uniform1f(simLocate("uPointerEnergy"), pointer.active ? (pointer.pressed ? 1 : 0.4) : 0);
    } else {
      gl.uniform2f(simLocate("uPointerUv"), pointer.rippleUv[0], pointer.rippleUv[1]);
      gl.uniform1f(simLocate("uPointerEnergy"), effectiveEffect() === MOUSE_EFFECTS.ripple ? pointer.rippleImpulse : 0);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, simWrite.framebuffer);
    gl.viewport(0, 0, simWrite.width, simWrite.height);
    drawQuad();
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    const previousRead = simRead;
    simRead = simWrite;
    simWrite = previousRead;
    simInitialized = true;
    pointer.rippleImpulse = 0;
  }

  function setRaymarchUniforms(elapsed) {
    const u = raymarchLocate;
    gl.uniform1f(u("uTime"), elapsed);
    gl.uniform2f(u("uResolution"), width, height);
    gl.uniform1f(u("uSpeed"), preset.speed);
    gl.uniform1f(u("uGooeyness"), preset.gooeyness);
    gl.uniform1f(u("uCameraDistance"), currentView.cameraDistance);
    gl.uniform1f(u("uCameraOrbit"), currentView.cameraOrbit);
    gl.uniform1f(u("uViewScale"), currentView.viewScale);
    gl.uniform1f(u("uExposure"), preset.exposure);
    gl.uniform1i(u("uViewMode"), currentView.viewMode);
    gl.uniform3f(u("uMouseSpherePos"), pointer.current[0], pointer.current[1], pointer.current[2]);
    gl.uniform1f(u("uMouseSphereRadius"), pointer.radius);
    gl.uniform3f(u("uMouseRippleOrigin"), 0, 0, 0);
    gl.uniform1f(u("uMouseRippleAge"), pointer.rippleAge);
    gl.uniform1f(u("uMouseRippleEnergy"), pointer.rippleEnergy);
    gl.uniform1i(u("uMouseEffect"), effectiveEffect());
    gl.uniform1f(u("uMouseStrength"), currentInteraction.strength);
    gl.uniform3f(u("uPaletteA"), ...currentPalette.a);
    gl.uniform3f(u("uPaletteB"), ...currentPalette.b);
    gl.uniform3f(u("uPaletteC"), ...currentPalette.c);
    const light = preset.lightDir ?? [-0.45, 0.78, 0.62];
    const lightLength = Math.hypot(...light) || 1;
    gl.uniform3f(u("uLightDir"), light[0] / lightLength, light[1] / lightLength, light[2] / lightLength);
    gl.uniform1f(u("uSeed"), currentTuning.seed);
    gl.uniform1f(u("uWarp"), currentTuning.warp);
    gl.uniform1f(u("uTwist"), currentTuning.twist);
    gl.uniform1f(u("uFieldScale"), currentTuning.fieldScale);
    if (dynamics?.uniforms) {
      for (const [name, spec] of Object.entries(dynamics.uniforms)) {
        gl.uniform3fv(u(name), spec.value);
      }
    }
    const grayscott = activeSimMode() === SIM_MODES.grayscott && simInitialized;
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, grayscott ? simRead.texture : neutralSimTexture);
    gl.uniform1i(u("tSimulation"), 0);
    gl.uniform1f(u("uSimulationMix"), grayscott ? 1 : 0);
  }

  function setPostUniforms(elapsed) {
    const u = postLocate;
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, sceneTarget.texture);
    gl.uniform1i(u("tDiffuse"), 0);
    const waveSim = activeSimMode() === SIM_MODES.wave && simInitialized;
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, waveSim ? simRead.texture : neutralSimTexture);
    gl.uniform1i(u("tSimulation"), 1);
    gl.uniform1f(u("uSimulationMix"), 1);
    gl.uniform2f(u("uResolution"), width, height);
    gl.uniform1f(u("uTime"), elapsed);
    gl.uniform1f(u("uDotSize"), quality.dotSize);
    gl.uniform1f(u("uDotGap"), quality.dotGap);
    gl.uniform1f(u("uDotRadius"), 0.72);
    gl.uniform1i(u("uDotMode"), DOT_MODES[activeDotMode] ?? DOT_MODES.round);
    gl.uniform1f(u("uScanlines"), preset.scanlines);
    gl.uniform1f(u("uBloom"), preset.bloom);
    gl.uniform1f(u("uVignette"), 0.78);
    gl.uniform1f(u("uChromatic"), 0.42);
    gl.uniform1i(u("uMouseEffect"), effectiveEffect());
    gl.uniform1f(u("uMouseStrength"), currentInteraction.strength);
    gl.uniform2f(u("uMouseRippleUv"), pointer.rippleUv[0], pointer.rippleUv[1]);
    gl.uniform1f(u("uMouseRippleAge"), pointer.rippleAge);
    gl.uniform1f(u("uMouseRippleEnergy"), pointer.rippleEnergy);
    gl.uniform3f(u("uPaletteB"), ...currentPalette.b);
    gl.uniform3f(u("uPaletteC"), ...currentPalette.c);
  }

  function renderFrame(now) {
    if (destroyed) return;
    const dt = Math.min(0.05, Math.max(0.001, (now - lastFrameTime) / 1000));
    lastFrameTime = now;
    if (!reducedMotion) animationTime += dt * motionSpeed;
    const elapsed = reducedMotion ? 0 : animationTime;

    const damp = 1 - Math.pow(0.001, dt);
    for (let axis = 0; axis < 3; axis += 1) {
      pointer.current[axis] += (pointer.target[axis] - pointer.current[axis]) * damp;
    }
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
    } else if (effectiveEffect() === MOUSE_EFFECTS.ripple || simInitialized) {
      stepSimulation(dt, elapsed);
    }

    gl.useProgram(raymarchProgram);
    setRaymarchUniforms(elapsed);
    gl.bindFramebuffer(gl.FRAMEBUFFER, sceneTarget.framebuffer);
    gl.viewport(0, 0, width, height);
    drawQuad();

    gl.useProgram(postProgram);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, width, height);
    setPostUniforms(elapsed);
    drawQuad();

    if (!firstFrameRendered) {
      firstFrameRendered = true;
      try {
        options.onReady?.(getState());
      } catch (error) {
        console.error("PhysicHero onReady failed", error);
      }
    }

    fpsFrameCount += 1;
    if (!qualityLocked && now - fpsWindowStart > 2400) {
      const fps = (fpsFrameCount * 1000) / (now - fpsWindowStart);
      fpsFrameCount = 0;
      fpsWindowStart = now;
      const index = QUALITY_ORDER.indexOf(qualityKey);
      const higherTier = index < QUALITY_ORDER.length - 1 ? QUALITY_ORDER[index + 1] : null;
      if (fps < quality.fpsFloor && index > 0) {
        failedTiers.add(qualityKey);
        goodWindows = 0;
        qualityKey = QUALITY_ORDER[index - 1];
        quality = QUALITY_TIERS[qualityKey];
        rebuildPrograms();
        resize();
        notify("fps-downgrade");
      } else if (fps > quality.fpsCeiling && higherTier && !failedTiers.has(higherTier)) {
        goodWindows += 1;
        if (goodWindows >= 2) {
          goodWindows = 0;
          qualityKey = higherTier;
          quality = QUALITY_TIERS[qualityKey];
          rebuildPrograms();
          resize();
          notify("fps-upgrade");
        }
      } else {
        goodWindows = 0;
      }
    }

    if (running && pageVisible && visible && !reducedMotion) {
      rafId = window.requestAnimationFrame(renderFrame);
    }
  }

  function getState() {
    return {
      standalone: true,
      preset: preset.id,
      quality: qualityKey,
      running,
      visible,
      reducedMotion,
      pixelRatio: dpr,
      viewMode: currentView.viewMode,
      viewScale: currentView.viewScale,
      dotMode: activeDotMode,
      seed: recipeSeed,
      motionSpeed,
      interaction: { ...currentInteraction },
      tuning: { ...currentTuning },
      simulation: {
        width: simTargetA?.width ?? 0,
        height: simTargetA?.height ?? 0,
        initialized: simInitialized,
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
        console.error("PhysicHero state callback failed", error);
      }
    });
    try {
      options.onStateChange?.(snapshot);
    } catch (error) {
      console.error("PhysicHero onStateChange failed", error);
    }
  }

  function resetSimulation() {
    pointer.rippleAge = 9;
    pointer.rippleEnergy = 0;
    pointer.rippleImpulse = 0;
    simInitialized = false;
  }

  function maybeResume() {
    if (!destroyed && running && pageVisible && visible && !reducedMotion) {
      window.cancelAnimationFrame(rafId);
      rafId = window.requestAnimationFrame(renderFrame);
    }
  }

  function renderOnce() {
    renderFrame(performance.now());
  }

  function start() {
    if (destroyed || running) return;
    running = true;
    lastFrameTime = performance.now();
    if (reducedMotion) {
      renderOnce();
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

  function setPreset(name) {
    const next = PHYSIC_HERO_PRESETS[name] ? PHYSIC_HERO_PRESETS[name] : getPreset(DEFAULT_PRESET);
    if (next.id === preset.id) return;
    preset = next;
    dynamics = typeof preset.dynamic === "function" ? preset.dynamic() : null;
    activeDotMode = preset.dotMode;
    currentView = {
      cameraDistance: preset.cameraDistance,
      cameraOrbit: preset.cameraOrbit ?? 0,
      viewScale: preset.viewScale ?? 1,
      viewMode: preset.viewMode ?? 0,
    };
    currentPalette = {
      a: [...preset.paletteA],
      b: [...preset.paletteB],
      c: [...preset.paletteC],
    };
    rebuildPrograms();
    resetSimulation();
    notify("preset");
    maybeResume();
    if (reducedMotion) renderOnce();
  }

  function setQuality(name, { lock = true } = {}) {
    if (name === "auto") {
      qualityLocked = false;
      name = detectMobile() ? "low" : detectGpuTier(gl);
      lock = false;
    }
    if (!QUALITY_TIERS[name]) return;
    if (name === qualityKey) {
      qualityLocked = lock;
      notify("quality");
      return;
    }
    qualityLocked = lock;
    qualityKey = name;
    quality = QUALITY_TIERS[qualityKey];
    rebuildPrograms();
    resize();
    resetSimulation();
    notify("quality");
    maybeResume();
    if (reducedMotion) renderOnce();
  }

  function setPalette(palette = {}) {
    if (palette.a) currentPalette.a = [...palette.a];
    if (palette.b) currentPalette.b = [...palette.b];
    if (palette.c) currentPalette.c = [...palette.c];
    notify("palette");
    if (reducedMotion) renderOnce();
  }

  function setDotMode(mode) {
    if (!(mode in DOT_MODES)) return;
    activeDotMode = mode;
    notify("dot-mode");
    if (reducedMotion) renderOnce();
  }

  function setView(view = {}) {
    currentView = {
      cameraDistance: view.cameraDistance ?? currentView.cameraDistance,
      cameraOrbit: view.cameraOrbit ?? currentView.cameraOrbit,
      viewScale: view.viewScale ?? currentView.viewScale,
      viewMode: view.viewMode ?? currentView.viewMode,
    };
    notify("view");
    if (reducedMotion) renderOnce();
  }

  function setSpeed(speed) {
    motionSpeed = clamp(Number.isFinite(Number(speed)) ? Number(speed) : 1, 0, 3);
    notify("speed");
  }

  function setInteraction(interaction = {}) {
    const previousEffect = currentInteraction.effect;
    currentInteraction = {
      effect: resolveMouseEffect(interaction.effect ?? currentInteraction.effect),
      strength: clamp(interaction.strength ?? currentInteraction.strength, 0, 2),
    };
    if (activeSimMode() !== SIM_MODES.grayscott
      && (previousEffect !== currentInteraction.effect || currentInteraction.effect !== MOUSE_EFFECTS.ripple)) {
      resetSimulation();
    }
    if (currentInteraction.effect === MOUSE_EFFECTS.ripple && previousEffect !== currentInteraction.effect) {
      pointer.lastImpulseAt = performance.now();
    }
    notify("interaction");
  }

  function setPointerEffect(effect, strength = currentInteraction.strength) {
    setInteraction({ effect, strength });
  }

  function setSeed(seed) {
    recipeSeed = String(seed ?? recipeSeed).trim() || recipeSeed;
    notify("seed");
    return recipeSeed;
  }

  function setTuning(tuning = {}) {
    currentTuning = {
      seed: clamp01(tuning.seed ?? currentTuning.seed),
      warp: clamp01(tuning.warp ?? currentTuning.warp),
      twist: clamp(tuning.twist ?? currentTuning.twist, -1, 1),
      fieldScale: clamp(tuning.fieldScale ?? currentTuning.fieldScale, 0.4, 2.6),
    };
    notify("tuning");
    if (reducedMotion) renderOnce();
  }

  function exportRecipe() {
    return {
      v: RECIPE_VERSION,
      seed: recipeSeed,
      preset: preset.id,
      quality: qualityLocked ? qualityKey : "auto",
      dots: activeDotMode,
      palette: {
        a: [...currentPalette.a],
        b: [...currentPalette.b],
        c: [...currentPalette.c],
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
      performance: {
        resolvedQuality: qualityKey,
        pixelRatio: dpr,
        renderScale: quality.renderScale ?? 1,
        detail: quality.detail ?? 2,
        marchSteps: quality.marchSteps,
        aoSteps: quality.aoSteps,
        shadowSteps: quality.shadowSteps,
      },
    };
  }

  function exportRecipeUrl() {
    return encodeRecipe(exportRecipe());
  }

  function applyRecipe(input) {
    const recipe = typeof input === "string" ? decodeRecipe(input) : input ? normalizeRecipe(input) : null;
    if (!recipe) return null;
    setQuality(recipe.quality);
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
    if (reducedMotion) renderOnce();
    return recipe;
  }

  function updatePointer(event) {
    if (destroyed) return;
    const point = event.touches?.[0] || event;
    const rect = mount.getBoundingClientRect();
    const localX = (point.clientX - rect.left) / Math.max(rect.width, 1);
    const localY = (point.clientY - rect.top) / Math.max(rect.height, 1);
    const aspect = Math.max(rect.width, 1) / Math.max(rect.height, 1);
    pointer.active = true;
    pointer.target[0] = (localX * 2 - 1) * aspect * 2.05;
    pointer.target[1] = -(localY * 2 - 1) * 1.58;
    pointer.uv[0] = clamp01(localX);
    pointer.uv[1] = clamp01(1 - localY);
    const now = performance.now();
    const dx = pointer.target[0] - pointer.lastTarget[0];
    const dy = pointer.target[1] - pointer.lastTarget[1];
    const targetDelta = pointer.hasTarget ? Math.hypot(dx, dy) : 0.24;
    const pressImpulse = pointer.pressed && now - pointer.lastImpulseAt > 85;
    const hoverImpulse = targetDelta > 0.12 && now - pointer.lastImpulseAt > 380;
    const firstImpulse = !pointer.hasTarget || now - pointer.lastImpulseAt > 1100;
    if (effectiveEffect() === MOUSE_EFFECTS.ripple && (pressImpulse || hoverImpulse || firstImpulse)) {
      pointer.rippleUv[0] = clamp01(localX);
      pointer.rippleUv[1] = clamp01(1 - localY);
      pointer.rippleAge = 0;
      const hoverEnergy = 0.24 + Math.min(targetDelta, 0.3) * 0.95;
      pointer.rippleEnergy = clamp(pointer.pressed ? 1.1 : hoverEnergy, 0.2, 1.3);
      pointer.rippleImpulse = Math.max(pointer.rippleImpulse, pointer.rippleEnergy);
      pointer.lastImpulseAt = now;
    }
    pointer.lastTarget[0] = pointer.target[0];
    pointer.lastTarget[1] = pointer.target[1];
    pointer.hasTarget = true;
  }

  function pointerLeave() {
    pointer.active = false;
    pointer.pressed = false;
  }

  function onPointerDown(event) {
    pointer.pressed = true;
    updatePointer(event);
  }

  function onPointerUp() {
    pointer.pressed = false;
  }

  function onVisibilityChange() {
    pageVisible = !document.hidden;
    if (!pageVisible) {
      window.cancelAnimationFrame(rafId);
    } else {
      maybeResume();
    }
  }

  let resizeTimer = 0;
  function scheduleResize() {
    window.clearTimeout(resizeTimer);
    resizeTimer = window.setTimeout(() => {
      resize();
      if (reducedMotion) renderOnce();
    }, 80);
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
    destroyTarget(gl, sceneTarget);
    destroyTarget(gl, simTargetA);
    destroyTarget(gl, simTargetB);
    gl.deleteTexture(neutralSimTexture);
    gl.deleteBuffer(quadBuffer);
    if (raymarchProgram) gl.deleteProgram(raymarchProgram);
    if (postProgram) gl.deleteProgram(postProgram);
    gl.deleteProgram(simProgram);
    gl.getExtension("WEBGL_lose_context")?.loseContext();
    canvas.remove();
    stateCallbacks.clear();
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
    }, { threshold: [0, 0.01, 0.5] })
    : null;
  visibilityObserver?.observe(mount);

  try {
    rebuildPrograms();
  } catch (error) {
    console.error(error);
    canvas.remove();
    return createFallback(mount, "PhysicHero shader compile failed on this device.");
  }
  resize();
  if (options.recipe) applyRecipe(options.recipe);
  if (options.autostart !== false) start();
  if (reducedMotion) renderOnce();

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

// ---------------------------------------------------------------------------
// <physic-hero> custom element
// ---------------------------------------------------------------------------

function parseMaybeJson(text) {
  if (!text) return null;
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}

export class PhysicHeroElement extends HTMLElement {
  static get observedAttributes() {
    return ["preset", "seed", "palette", "dots", "quality", "speed", "pointer", "pointer-strength", "view", "recipe"];
  }

  constructor() {
    super();
    this.hero = null;
  }

  connectedCallback() {
    if (this.hero) return;
    const computed = getComputedStyle(this);
    if (computed.display === "inline") this.style.display = "block";
    if (computed.position === "static") {
      this.style.position = "relative";
      if (!this.style.minHeight) this.style.minHeight = "320px";
    }
    const recipeAttr = this.getAttribute("recipe");
    const paletteAttr = this.getAttribute("palette");
    const viewAttr = this.getAttribute("view");
    this.hero = createStandalonePhysicHero({
      mount: this,
      preset: this.getAttribute("preset") || DEFAULT_PRESET,
      seed: this.getAttribute("seed") || undefined,
      quality: this.getAttribute("quality") || "auto",
      speed: this.getAttribute("speed") ?? 1,
      pointer: this.getAttribute("pointer") || "bend",
      pointerStrength: this.getAttribute("pointer-strength") ?? 1,
      recipe: recipeAttr || undefined,
      autostart: this.getAttribute("autostart") !== "false",
    });
    if (!recipeAttr) {
      if (paletteAttr) this.#applyPalette(paletteAttr);
      if (viewAttr) this.#applyView(viewAttr);
      const dots = this.getAttribute("dots");
      if (dots) this.hero.setDotMode(dots);
    }
  }

  disconnectedCallback() {
    this.hero?.destroy();
    this.hero = null;
  }

  attributeChangedCallback(name, oldValue, newValue) {
    if (!this.hero || oldValue === newValue) return;
    switch (name) {
      case "preset":
        this.hero.setPreset(newValue);
        break;
      case "seed":
        this.hero.setSeed(newValue);
        break;
      case "palette":
        this.#applyPalette(newValue);
        break;
      case "dots":
        this.hero.setDotMode(newValue);
        break;
      case "quality":
        this.hero.setQuality(newValue || "auto");
        break;
      case "speed":
        this.hero.setSpeed(newValue);
        break;
      case "pointer":
        this.hero.setInteraction({ effect: newValue });
        break;
      case "pointer-strength":
        this.hero.setInteraction({ strength: Number(newValue) });
        break;
      case "view":
        this.#applyView(newValue);
        break;
      case "recipe":
        this.hero.applyRecipe(newValue);
        break;
      default:
        break;
    }
  }

  #applyPalette(value) {
    const named = PALETTES[value];
    const palette = named || parseMaybeJson(value);
    if (palette?.a && palette?.b && palette?.c) this.hero.setPalette(palette);
  }

  #applyView(value) {
    const named = VIEWS[value];
    const view = named || parseMaybeJson(value);
    if (view) this.hero.setView(view);
  }

  get recipe() {
    return this.hero?.exportRecipe() ?? null;
  }

  get recipeUrl() {
    return this.hero?.exportRecipeUrl() ?? "";
  }
}

if (typeof customElements !== "undefined" && !customElements.get("physic-hero")) {
  customElements.define("physic-hero", PhysicHeroElement);
}

export { DOT_MODES, QUALITY_TIERS, PHYSIC_HERO_PRESETS, PALETTES, VIEWS, listPresets };
