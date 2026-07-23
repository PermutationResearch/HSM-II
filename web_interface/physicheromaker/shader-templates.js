// Shared GLSL templates for PhysicHeroMaker.
// Consumed by both the three.js engine (physicheromaker.js) and the
// zero-dependency standalone engine (physic-hero.js). Everything here is
// plain strings and plain data so it runs in Node for contract tests.

export const FAR_DISTANCE = "18.0";
export const SURFACE_DISTANCE = "0.0018";

export const SIM_MODES = {
  wave: 0,
  grayscott: 1,
};

export const VERTEX_SHADER = `
varying vec2 vUv;

void main() {
  vUv = uv;
  gl_Position = vec4(position.xy, 0.0, 1.0);
}
`;

// Standalone engines have no `uv`/`position` attribute conventions from three,
// so they use this explicit variant with the same varying contract.
export const RAW_VERTEX_SHADER = `
attribute vec2 aPosition;
varying vec2 vUv;

void main() {
  vUv = aPosition * 0.5 + 0.5;
  gl_Position = vec4(aPosition, 0.0, 1.0);
}
`;

function presetDefines(preset) {
  const defines = preset.defines || {};
  return Object.entries(defines)
    .map(([name, value]) => `#define ${name} ${value}`)
    .join("\n");
}

export function buildRaymarchFragment(preset, quality) {
  return `
precision highp float;

#define MARCH_STEPS ${quality.marchSteps}
#define AO_STEPS ${quality.aoSteps}
#define SHADOW_STEPS ${quality.shadowSteps}
#define DETAIL ${quality.detail ?? 2}
#define FAR_DISTANCE ${FAR_DISTANCE}
#define SURFACE_DISTANCE ${SURFACE_DISTANCE}
#define MARCH_RELAX ${(preset.marchRelax ?? 1).toFixed(2)}
${presetDefines(preset)}

uniform float uTime;
uniform vec2 uResolution;
uniform float uSpeed;
uniform float uGooeyness;
uniform float uCameraDistance;
uniform float uCameraOrbit;
uniform float uViewScale;
uniform float uExposure;
uniform int uViewMode;
uniform vec3 uMouseSpherePos;
uniform float uMouseSphereRadius;
uniform vec3 uMouseRippleOrigin;
uniform float uMouseRippleAge;
uniform float uMouseRippleEnergy;
uniform int uMouseEffect;
uniform float uMouseStrength;
uniform vec3 uPaletteA;
uniform vec3 uPaletteB;
uniform vec3 uPaletteC;
uniform vec3 uLightDir;
uniform float uSeed;
uniform float uWarp;
uniform float uTwist;
uniform float uFieldScale;
uniform sampler2D tSimulation;
uniform float uSimulationMix;

varying vec2 vUv;

float hash21(vec2 p) {
  p = fract(p * vec2(123.34, 456.21));
  p += dot(p, p + 45.32);
  return fract(p.x * p.y);
}

mat2 rot2(float a) {
  float s = sin(a);
  float c = cos(a);
  return mat2(c, -s, s, c);
}

float smin(float a, float b, float k) {
  float h = clamp(0.5 + 0.5 * (b - a) / k, 0.0, 1.0);
  return mix(b, a, h) - k * h * (1.0 - h);
}

float sdSphere(vec3 p, vec3 center, float radius) {
  return length(p - center) - radius;
}

float sdCapsule(vec3 p, vec3 a, vec3 b, float radius) {
  vec3 pa = p - a;
  vec3 ba = b - a;
  float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
  return length(pa - ba * h) - radius;
}

float sdTorus(vec3 p, vec2 t) {
  vec2 q = vec2(length(p.xz) - t.x, p.y);
  return length(q) - t.y;
}

float sdOctahedron(vec3 p, float s) {
  p = abs(p);
  float m = p.x + p.y + p.z - s;
  vec3 q;
  if (3.0 * p.x < m) q = p.xyz;
  else if (3.0 * p.y < m) q = p.yzx;
  else if (3.0 * p.z < m) q = p.zxy;
  else return m * 0.57735027;
  float k = clamp(0.5 * (q.z - q.y + s), 0.0, s);
  return length(vec3(q.x, q.y - s + k, q.z - k));
}

${preset.sdf}

${preset.albedo}

float mouseFalloff(vec3 p) {
  if (uMouseSphereRadius <= 0.001 || uMouseStrength <= 0.001) return 0.0;
  float dist = length(p - uMouseSpherePos);
  float reach = max(0.12, uMouseSphereRadius * 2.35);
  return smoothstep(reach, 0.0, dist) * uMouseStrength;
}

vec3 mouseWarp(vec3 p) {
  if (uMouseEffect == 2) {
    return p;
  }

  float influence = mouseFalloff(p);
  if (influence <= 0.0001) return p;
  vec3 delta = p - uMouseSpherePos;
  vec3 dir = normalize(delta + vec3(0.001, 0.002, 0.003));
  if (uMouseEffect == 1) {
    p += dir * influence * 0.42;
  } else if (uMouseEffect == 3) {
    vec2 local = p.xy - uMouseSpherePos.xy;
    local *= rot2(influence * (1.35 + 0.35 * sin(uTime * 1.7)));
    p.xy = uMouseSpherePos.xy + local;
  } else if (uMouseEffect == 4) {
    p -= dir * influence * 0.5;
  } else if (uMouseEffect == 5) {
    p.xy *= rot2(0.1 * influence * sin(uTime * 8.0 + length(delta.xy) * 12.0));
  }
  return p;
}

float mouseFieldSDF(vec3 p) {
  if (uMouseEffect == 2) {
    return 99.0;
  }

  if (uMouseSphereRadius <= 0.001 || uMouseStrength <= 0.001) return 99.0;
  vec3 q = p - uMouseSpherePos;
  if (uMouseEffect == 0) {
    return sdSphere(p, uMouseSpherePos, uMouseSphereRadius);
  }
  if (uMouseEffect == 3) {
    vec3 r = q;
    r.xy *= rot2(uTime * 1.4);
    return sdTorus(r.xzy, vec2(max(0.16, uMouseSphereRadius * 0.74), 0.022));
  }
  if (uMouseEffect == 4) {
    return -sdSphere(p, uMouseSpherePos, uMouseSphereRadius * 0.82);
  }
  if (uMouseEffect == 5) {
    float a = sdCapsule(q, vec3(-uMouseSphereRadius, 0.0, 0.0), vec3(uMouseSphereRadius, 0.0, 0.0), 0.024);
    float b = sdCapsule(q, vec3(0.0, -uMouseSphereRadius, 0.0), vec3(0.0, uMouseSphereRadius, 0.0), 0.018);
    float c = sdCapsule(q, vec3(0.0, 0.0, -uMouseSphereRadius * 0.75), vec3(0.0, 0.0, uMouseSphereRadius * 0.75), 0.014);
    return min(min(a, b), c);
  }
  return 99.0;
}

float sceneSDF(vec3 p) {
  float seedPhase = uSeed * 6.2831853;
  vec3 q = mouseWarp(p);
  q.xy *= rot2(uTwist * 0.28 * sin(uTime * 0.22 + seedPhase));
  q.yz *= rot2(uTwist * 0.18 * cos(uTime * 0.17 + seedPhase * 1.7));
  q.x += uWarp * 0.18 * sin(q.y * (1.45 + uFieldScale) + uTime * 0.62 + seedPhase);
  q.y += uWarp * 0.14 * sin(q.z * (1.65 + uFieldScale) - uTime * 0.48 + seedPhase * 1.3);
  q.z += uWarp * 0.16 * sin(q.x * (1.25 + uFieldScale) + uTime * 0.38 + seedPhase * 0.7);
  float d = heroSDF(q);
  if (uMouseSphereRadius > 0.001) {
    float pointerField = mouseFieldSDF(p);
    if (uMouseEffect == 4) {
      d = max(d, pointerField);
    } else if (pointerField < 98.0) {
      d = smin(d, pointerField, max(0.08, uGooeyness * 0.42));
    }
  }
  return d;
}

vec3 calcNormal(vec3 p) {
  // Tetrahedral gradient: 4 field taps instead of 6.
  const vec2 k = vec2(1.0, -1.0);
  const float h = 0.0015;
  return normalize(
    k.xyy * sceneSDF(p + k.xyy * h) +
    k.yyx * sceneSDF(p + k.yyx * h) +
    k.yxy * sceneSDF(p + k.yxy * h) +
    k.xxx * sceneSDF(p + k.xxx * h)
  );
}

float calcAO(vec3 pos, vec3 normal) {
  float occ = 0.0;
  float sca = 1.0;
  for (int i = 0; i < AO_STEPS; i++) {
    float h = 0.025 + 0.13 * float(i);
    float d = sceneSDF(pos + normal * h);
    occ += (h - d) * sca;
    sca *= 0.68;
  }
  return clamp(1.0 - 2.15 * occ, 0.0, 1.0);
}

float softShadow(vec3 ro, vec3 rd) {
  float res = 1.0;
  float t = 0.08;
  for (int i = 0; i < SHADOW_STEPS; i++) {
    float h = sceneSDF(ro + rd * t);
    res = min(res, 9.0 * h / t);
    t += clamp(h, 0.04, 0.42);
  }
  return clamp(res, 0.22, 1.0);
}

mat3 setCamera(vec3 ro, vec3 ta, float cr) {
  vec3 cw = normalize(ta - ro);
  vec3 cp = vec3(sin(cr), cos(cr), 0.0);
  vec3 cu = normalize(cross(cw, cp));
  vec3 cv = normalize(cross(cu, cw));
  return mat3(cu, cv, cw);
}

float raymarch(vec3 ro, vec3 rd, out vec3 hit) {
  // Over-relaxed sphere tracing with conservative fallback on overshoot.
  // MARCH_RELAX is per-preset: 1.0 (plain sphere tracing) for thin capsule
  // skeletons and ribbons, up to ~1.3 for bounded implicit fields whose
  // gradient correction makes overshoot recoverable.
  float travel = 0.0;
  float relax = MARCH_RELAX;
  float prevDist = 0.0;
  float prevStep = 0.0;
  for (int i = 0; i < MARCH_STEPS; i++) {
    hit = ro + rd * travel;
    float d = sceneSDF(hit);
    if (relax > 1.0 && abs(prevDist) + abs(d) < prevStep) {
      travel -= prevStep;
      relax = 1.0;
      hit = ro + rd * travel;
      d = sceneSDF(hit);
    }
    if (d < SURFACE_DISTANCE || travel > FAR_DISTANCE) break;
    prevStep = d * 0.78 * relax;
    prevDist = d;
    travel += prevStep;
  }
  return travel;
}

vec3 background(vec3 rd, vec2 p) {
  float vignette = pow(clamp(1.0 - length(p) * 0.36, 0.0, 1.0), 2.0);
  float starGrid = hash21(floor((p + vec2(uTime * 0.006, -uTime * 0.004)) * 155.0));
  float stars = smoothstep(0.988, 1.0, starGrid) * (0.3 + 0.7 * hash21(floor(p * 310.0)));
  vec3 base = vec3(0.006, 0.006, 0.01);
  vec3 haze = mix(uPaletteB, uPaletteC, 0.45) * vignette * 0.07;
  return base + haze + stars * 0.055;
}

vec3 acesTonemap(vec3 x) {
  // Narkowicz ACES approximation.
  return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
}

void main() {
  vec2 uv = vUv;
  vec2 p = uv * 2.0 - 1.0;
  p.x *= uResolution.x / max(uResolution.y, 1.0);
  p *= uViewScale;

  float t = uTime * 0.18 + uCameraOrbit;
  vec3 ro = vec3(0.18 * sin(t), 0.12 * cos(t * 0.8), uCameraDistance);
  vec3 ta = vec3(0.0, 0.0, 0.0);
  float roll = 0.0;
  float lens = 1.72;

  if (uViewMode == 1) {
    ro = vec3(sin(t) * 1.25, 0.38 * cos(t * 0.7), uCameraDistance + 0.42 * cos(t));
    ta = vec3(0.2 * sin(t * 0.6), 0.12 * cos(t * 0.9), 0.0);
  } else if (uViewMode == 2) {
    ro = vec3(0.0, uCameraDistance * 0.42, uCameraDistance * 0.9);
    ta = vec3(0.0, -0.18, 0.0);
    roll = 0.08 * sin(t * 1.4);
    lens = 1.45;
  } else if (uViewMode == 3) {
    ro = vec3(sin(t) * uCameraDistance * 0.34, uCameraDistance * 0.78, cos(t) * uCameraDistance * 0.34);
    ta = vec3(0.0, 0.0, 0.0);
    lens = 1.6;
  } else if (uViewMode == 4) {
    ro = vec3(-uCameraDistance * 0.52 + 0.18 * sin(t), 0.2 * cos(t * 1.1), uCameraDistance * 0.72);
    ta = vec3(0.05 * sin(t * 0.5), 0.0, 0.0);
    lens = 1.28;
  }

  mat3 camera = setCamera(ro, ta, roll);
  vec3 rd = camera * normalize(vec3(p, lens));

  vec3 hit = vec3(0.0);
  float travel = raymarch(ro, rd, hit);
  vec3 col = background(rd, p);

  if (travel < FAR_DISTANCE) {
    vec3 n = calcNormal(hit);
    vec3 lightDir = normalize(uLightDir);
    float diffuse = max(dot(n, lightDir), 0.0);
    float halfSpec = pow(max(dot(reflect(-lightDir, n), -rd), 0.0), 42.0);
    float fresnel = pow(clamp(1.0 - dot(n, -rd), 0.0, 1.0), 2.7);
    float ao = calcAO(hit, n);
    float shadow = softShadow(hit + n * 0.025, lightDir);
    float rim = pow(clamp(dot(n, normalize(vec3(-0.35, -0.2, 1.0))) * 0.5 + 0.5, 0.0, 1.0), 3.0);
    vec3 albedo = heroAlbedo(hit, n, fresnel);
    vec3 lit = albedo * (0.18 + diffuse * shadow * 1.05) * ao;
    lit += uPaletteC * fresnel * 0.42;
    lit += vec3(1.0) * halfSpec * 0.65;
    lit += uPaletteB * rim * 0.16;
    float fog = exp(-travel * 0.045);
    col = mix(col, lit * uExposure, fog);
  }

  col = max(col, vec3(0.0));
  col = mix(col, acesTonemap(col * 1.04), 0.62);
  col = pow(col, vec3(0.94));
  gl_FragColor = vec4(col, 1.0);
}
`;
}

export function buildPostFragment(quality) {
  return `
precision highp float;

#define BLOOM_SAMPLES ${quality.bloomSamples}

uniform sampler2D tDiffuse;
uniform vec2 uResolution;
uniform float uTime;
uniform float uDotSize;
uniform float uDotGap;
uniform float uDotRadius;
uniform int uDotMode;
uniform float uScanlines;
uniform float uBloom;
uniform float uVignette;
uniform float uChromatic;
uniform int uMouseEffect;
uniform float uMouseStrength;
uniform vec2 uMouseRippleUv;
uniform float uMouseRippleAge;
uniform float uMouseRippleEnergy;
uniform vec3 uPaletteB;
uniform vec3 uPaletteC;
uniform sampler2D tSimulation;
uniform float uSimulationMix;

varying vec2 vUv;

vec4 sampleSimulation(vec2 uv) {
 vec4 sim = texture2D(tSimulation, clamp(uv, vec2(0.001), vec2(0.999)));
 return vec4(sim.r * 2.0 - 1.0, sim.g * 2.0 - 1.0, sim.b, sim.a);
}

vec2 simulationGradient(vec2 uv) {
 if (uMouseEffect != 2) return vec2(0.0);
 vec2 px = 1.0 / max(uResolution, vec2(1.0));
 float hL = sampleSimulation(uv - vec2(px.x, 0.0) * 2.0).r;
 float hR = sampleSimulation(uv + vec2(px.x, 0.0) * 2.0).r;
 float hD = sampleSimulation(uv - vec2(0.0, px.y) * 2.0).r;
 float hU = sampleSimulation(uv + vec2(0.0, px.y) * 2.0).r;
 return vec2(hR - hL, hU - hD);
}

float screenRippleEnvelope(vec2 uv) {
 if (uMouseEffect != 2 || uMouseStrength <= 0.001) return 0.0;
 vec4 sim = sampleSimulation(uv);
 vec2 grad = simulationGradient(uv);
 float height = abs(sim.r) * uSimulationMix;
 float slope = length(grad) * uSimulationMix;
 float packet = smoothstep(0.010, 0.120, height) * 0.36;
 packet += smoothstep(0.003, 0.040, slope) * 0.70;
 packet += (sim.b * 0.13 + sim.a * 0.05) * uSimulationMix;
 return clamp(packet * uMouseStrength, 0.0, 1.0);
}

vec2 screenRippleOffset(vec2 uv) {
 if (uMouseEffect != 2) return vec2(0.0);
 float envelope = screenRippleEnvelope(uv);
 vec2 grad = simulationGradient(uv);
 float slope = length(grad);
 if (envelope <= 0.0001 || slope <= 0.00005) return vec2(0.0);
 float refraction = mix(0.040, 0.105, clamp(slope * 22.0, 0.0, 1.0));
 return grad * refraction * envelope * uMouseStrength * uSimulationMix;
}

vec3 sampleScene(vec2 uv) {
  vec2 px = 1.0 / max(uResolution, vec2(1.0));
  float chroma = uChromatic * 0.7;
  float r = texture2D(tDiffuse, uv + vec2(px.x, 0.0) * chroma).r;
  float g = texture2D(tDiffuse, uv).g;
  float b = texture2D(tDiffuse, uv - vec2(px.x, 0.0) * chroma).b;
  return vec3(r, g, b);
}

float dotShape(vec2 frag) {
  float pitch = max(1.0, uDotSize + uDotGap);
  vec2 cell = fract(frag / pitch) - 0.5;
  float radius = clamp((uDotSize / pitch) * 0.5 * uDotRadius, 0.08, 0.48);
  float d;
  if (uDotMode == 1) {
    d = max(abs(cell.x), abs(cell.y));
  } else if (uDotMode == 2) {
    d = abs(cell.x) + abs(cell.y);
    radius *= 1.25;
  } else if (uDotMode == 3) {
    d = abs(cell.y) + 0.16 * abs(cell.x);
    radius *= 0.78;
  } else if (uDotMode == 4) {
    float bar = min(abs(cell.x), abs(cell.y));
    float cap = max(abs(cell.x), abs(cell.y));
    return smoothstep(radius + 0.06, radius - 0.06, bar) * smoothstep(0.5, 0.18, cap);
  } else if (uDotMode == 5) {
    float ring = abs(length(cell) - radius * 0.78);
    return smoothstep(0.07, 0.018, ring);
  } else if (uDotMode == 6) {
    vec2 h = abs(cell);
    d = max(h.x * 0.866 + h.y * 0.5, h.y);
    radius *= 1.05;
  } else if (uDotMode == 7) {
    float column = step(0.18, abs(cell.x));
    float glyph = min(abs(cell.x), abs(cell.y + 0.18 * sin(floor(frag.x / pitch) + uTime * 6.0)));
    return (1.0 - column * 0.35) * smoothstep(radius * 0.74, radius * 0.22, glyph);
  } else {
    d = length(cell);
  }
  return smoothstep(radius + 0.055, radius - 0.055, d);
}

void main() {
  vec2 uv = vUv;
  vec2 px = 1.0 / max(uResolution, vec2(1.0));
  vec2 rippleOffset = screenRippleOffset(uv);
  float rippleEnvelope = screenRippleEnvelope(uv);
  float rippleSlope = length(simulationGradient(uv));
  vec3 color = sampleScene(uv + rippleOffset);
  vec3 bloom = color;

  for (int i = 1; i <= BLOOM_SAMPLES; i++) {
    float f = float(i);
    vec2 o = px * f * 1.65;
    bloom += sampleScene(uv + rippleOffset + vec2(o.x, 0.0));
    bloom += sampleScene(uv + rippleOffset - vec2(o.x, 0.0));
    bloom += sampleScene(uv + rippleOffset + vec2(0.0, o.y));
    bloom += sampleScene(uv + rippleOffset - vec2(0.0, o.y));
  }

  bloom /= float(1 + BLOOM_SAMPLES * 4);
  color = mix(color, bloom * 1.28, uBloom);

  float mask = dotShape(gl_FragCoord.xy + rippleOffset * uResolution * 9.0);
  float scan = 1.0 - uScanlines * 0.2 * (0.5 + 0.5 * sin(gl_FragCoord.y * 3.14159));
  vec2 centered = uv * 2.0 - 1.0;
  float vig = smoothstep(1.36, 0.22, dot(centered, centered));
  color *= mix(0.34, 1.0, mask);
  color *= scan;
  color *= mix(1.0 - uVignette * 0.58, 1.0, vig);
  float surfacePresence = smoothstep(0.035, 0.22, dot(color, vec3(0.299, 0.587, 0.114)));
  float caustic = rippleEnvelope * smoothstep(0.004, 0.055, rippleSlope) * surfacePresence;
  color *= 1.0 + caustic * 0.035;
  color += (uPaletteC * 0.030 + vec3(1.0) * 0.009) * caustic;
  color += pow(max(color, vec3(0.0)), vec3(2.0)) * 0.06;

  gl_FragColor = vec4(color, 1.0);
}
`;
}

// Dual-mode simulation pass.
// Mode 0 (wave): damped 2D wave equation driven by pointer ring impulses.
//   State encoding: r,g = height,velocity signed (x*0.5+0.5), b = density, a = memory.
// Mode 1 (grayscott): Gray-Scott reaction-diffusion.
//   State encoding: r,g = u,v raw in [0,1], b = unused, a = initialized flag/memory.
export const SIMULATION_FRAGMENT = `
precision highp float;

uniform sampler2D tPrevSimulation;
uniform vec2 uResolution;
uniform vec2 uPointerUv;
uniform float uPointerEnergy;
uniform int uMouseEffect;
uniform float uMouseStrength;
uniform float uDelta;
uniform float uTime;
uniform int uSimMode;

varying vec2 vUv;

float hash21(vec2 p) {
  p = fract(p * vec2(123.34, 456.21));
  p += dot(p, p + 45.32);
  return fract(p.x * p.y);
}

vec4 decodeSimulation(vec4 state) {
  return vec4(state.r * 2.0 - 1.0, state.g * 2.0 - 1.0, state.b, state.a);
}

vec4 tapRaw(vec2 uv) {
  return texture2D(tPrevSimulation, clamp(uv, vec2(0.001), vec2(0.999)));
}

void main() {
  vec2 px = 1.0 / max(uResolution, vec2(1.0));
  vec4 rawCenter = tapRaw(vUv);
  vec4 rawL = tapRaw(vUv - vec2(px.x, 0.0));
  vec4 rawR = tapRaw(vUv + vec2(px.x, 0.0));
  vec4 rawD = tapRaw(vUv - vec2(0.0, px.y));
  vec4 rawU = tapRaw(vUv + vec2(0.0, px.y));

  if (uSimMode == 1) {
    // Gray-Scott reaction-diffusion on raw [0,1] channels.
    float u = rawCenter.r;
    float v = rawCenter.g;
    float seeded = rawCenter.a;

    if (seeded < 0.02) {
      u = 1.0;
      v = step(0.965, hash21(floor(vUv * 42.0) + 0.5)) * 0.85;
      gl_FragColor = vec4(u, v, 0.0, 1.0);
      return;
    }

    float lapU = rawL.r + rawR.r + rawD.r + rawU.r - 4.0 * u;
    float lapV = rawL.g + rawR.g + rawD.g + rawU.g - 4.0 * v;
    float feed = 0.0367 + 0.006 * sin(uTime * 0.05);
    float kill = 0.0649;
    float reaction = u * v * v;
    u += 0.2097 * lapU - reaction + feed * (1.0 - u);
    v += 0.105 * lapV + reaction - (feed + kill) * v;

    vec2 aspect = vec2(uResolution.x / max(uResolution.y, 1.0), 1.0);
    vec2 brushDelta = (vUv - uPointerUv) * aspect;
    float brush = exp(-dot(brushDelta, brushDelta) / 0.0006);
    v = clamp(v + brush * uPointerEnergy * uMouseStrength * 0.35, 0.0, 1.0);

    gl_FragColor = vec4(clamp(u, 0.0, 1.0), clamp(v, 0.0, 1.0), 0.0, 1.0);
    return;
  }

  vec4 center = decodeSimulation(rawCenter);
  float h = center.r;
  float v = center.g;
  float density = center.b;
  float memory = center.a;

  float hL = decodeSimulation(rawL).r;
  float hR = decodeSimulation(rawR).r;
  float hD = decodeSimulation(rawD).r;
  float hU = decodeSimulation(rawU).r;
  float laplace = (hL + hR + hD + hU - 4.0 * h);

  float dt = clamp(uDelta, 0.001, 0.033);
  v += laplace * 34.0 * dt;
  v *= exp(-dt * 3.35);
  h += v * dt;
  h *= exp(-dt * 0.82);
  density *= exp(-dt * 1.55);
  memory *= exp(-dt * 0.72);

  vec2 aspect = vec2(uResolution.x / max(uResolution.y, 1.0), 1.0);
  vec2 impulseDelta = (vUv - uPointerUv) * aspect;
  float impulseDist = length(impulseDelta);
  float crest = exp(-pow((impulseDist - 0.034) / 0.0065, 2.0));
  float trough = exp(-pow((impulseDist - 0.052) / 0.014, 2.0)) * 0.46;
  float centerQuiet = exp(-dot(impulseDelta, impulseDelta) / 0.00028);
  float edgeGate = smoothstep(0.008, 0.024, impulseDist);
  float brush = (crest - trough - centerQuiet * 0.10) * edgeGate;
  float rippleOnly = uMouseEffect == 2 ? 1.0 : 0.0;
  float impulse = brush * uPointerEnergy * uMouseStrength * rippleOnly;
  h += impulse * 0.08;
  v += impulse * 0.62;
  density = max(density, abs(impulse) * 0.10);
  memory = max(memory, abs(h) * 0.24);

  h = clamp(h, -0.98, 0.98);
  v = clamp(v, -0.98, 0.98);
  gl_FragColor = vec4(h * 0.5 + 0.5, v * 0.5 + 0.5, clamp(density, 0.0, 1.0), clamp(memory, 0.0, 1.0));
}
`;

// Plain-data uniform defaults, shared by both engines.
export function postUniformDefaults(quality) {
  return {
    uResolution: [1, 1],
    uTime: 0,
    uDotSize: quality.dotSize,
    uDotGap: quality.dotGap,
    uDotRadius: 0.72,
    uDotMode: 0,
    uScanlines: 0.4,
    uBloom: 0.55,
    uVignette: 0.78,
    uChromatic: 0.42,
    uMouseEffect: 0,
    uMouseStrength: 1,
    uMouseRippleUv: [0.5, 0.5],
    uMouseRippleAge: 9,
    uMouseRippleEnergy: 0,
    uPaletteB: [0.32, 0.58, 1.0],
    uPaletteC: [0.9, 0.38, 1.0],
    uSimulationMix: 1,
  };
}

export function simulationUniformDefaults() {
  return {
    uResolution: [1, 1],
    uPointerUv: [0.5, 0.5],
    uPointerEnergy: 0,
    uMouseEffect: 0,
    uMouseStrength: 1,
    uDelta: 0.016,
    uTime: 0,
    uSimMode: SIM_MODES.wave,
  };
}
