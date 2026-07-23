// detail feeds the shader's DETAIL define (heavy presets shed loop work at
// low detail); renderScale is an internal resolution multiplier on top of
// the DPR cap (the canvas upscales in CSS, which the CRT dot mask forgives);
// fpsFloor triggers a downgrade, fpsCeiling sustained across two windows
// allows an upgrade.
export const QUALITY_TIERS = {
  eco: {
    label: "Eco",
    detail: 0,
    pixelRatio: 1,
    renderScale: 0.62,
    marchSteps: 34,
    aoSteps: 0,
    shadowSteps: 0,
    dotSize: 7,
    dotGap: 3,
    bloomSamples: 2,
    fpsFloor: 0,
    fpsCeiling: 54,
  },
  low: {
    label: "Low",
    detail: 1,
    pixelRatio: 1,
    renderScale: 0.85,
    marchSteps: 44,
    aoSteps: 2,
    shadowSteps: 3,
    dotSize: 6,
    dotGap: 3,
    bloomSamples: 3,
    fpsFloor: 42,
    fpsCeiling: 56,
  },
  mid: {
    label: "Mid",
    detail: 2,
    pixelRatio: 1.25,
    renderScale: 1,
    marchSteps: 60,
    aoSteps: 3,
    shadowSteps: 4,
    dotSize: 5,
    dotGap: 2.5,
    bloomSamples: 5,
    fpsFloor: 46,
    fpsCeiling: 57,
  },
  high: {
    label: "High",
    detail: 3,
    pixelRatio: 1.5,
    renderScale: 1,
    marchSteps: 78,
    aoSteps: 3,
    shadowSteps: 5,
    dotSize: 4.75,
    dotGap: 2.25,
    bloomSamples: 5,
    fpsFloor: 50,
    fpsCeiling: 999,
  },
};

export const DOT_MODES = {
  round: 0,
  square: 1,
  diamond: 2,
  slit: 3,
  cross: 4,
  ring: 5,
  hex: 6,
  matrix: 7,
};

const META_SDF = `
float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  float k = uGooeyness;
  float a1 = t * 0.5;
  float a2 = a1 + 3.14159;
  vec3 c1 = vec3(cos(a1) * 2.35 + sin(t * 0.25) * 0.3, sin(a1 * 0.6) * 0.85 + cos(t * 0.4) * 0.2, sin(a1 * 0.35) * 0.65);
  vec3 c2 = vec3(cos(a2) * 2.25 + sin(t * 0.3) * 0.3, sin(a2 * 0.6) * 0.82 - cos(t * 0.35) * 0.2, sin(a2 * 0.35) * 0.6);
  vec3 c3 = c1 + vec3(sin(t * 1.8) * 0.9, cos(t * 2.2) * 0.9, sin(t * 1.5) * 0.6);
  vec3 c4 = c2 + vec3(-cos(t * 1.5) * 0.8, sin(t * 1.9) * 0.8, -cos(t * 1.7) * 0.5);
  vec3 c5 = vec3(sin(t * 0.7) * 2.9, cos(t * 0.55) * 1.15, cos(t * 0.45) * 0.7);
  vec3 c6 = vec3(-cos(t * 0.65) * 2.7, sin(t * 0.75) * 1.0, sin(t * 0.5) * 0.8);
  float d = sdSphere(p, c1, 1.18 + 0.07 * sin(t * 2.5));
  d = smin(d, sdSphere(p, c2, 1.05 + 0.07 * cos(t * 2.0)), k);
  d = smin(d, sdSphere(p, c3, 0.55), k * 0.72);
  d = smin(d, sdSphere(p, c4, 0.5), k * 0.72);
  d = smin(d, sdSphere(p, c5, 0.6), k * 0.82);
  d = smin(d, sdSphere(p, c6, 0.55), k * 0.82);
  return d;
}
`;

const META_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float t = uTime * 0.16;
  float bands = 0.5 + 0.5 * sin(2.8 * p.x + 2.2 * p.y + 1.6 * p.z + t * 8.0);
  vec3 pearly = mix(uPaletteA, uPaletteB, bands);
  vec3 rim = uPaletteC * pow(fresnel, 0.72);
  return pearly * (0.72 + 0.25 * bands) + rim;
}
`;

const LIGHTNING_SDF = `
float boltSegment(vec3 p, vec3 a, vec3 b, float r) {
  float warp = 0.08 * sin(9.0 * p.y + uTime * 4.0) + 0.05 * sin(17.0 * p.z - uTime * 3.0);
  p.x += warp;
  return sdCapsule(p, a, b, r);
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  float d = 99.0;
  vec3 root = vec3(-2.3, 0.9 * sin(t * 0.7), 0.25 * cos(t));
  vec3 mid = vec3(-0.55 + 0.25 * sin(t * 1.2), 0.3 * cos(t * 1.5), 0.6 * sin(t * 0.6));
  vec3 end = vec3(2.2, -0.8 * sin(t * 0.8), -0.2 * cos(t * 1.4));
  d = min(d, boltSegment(p, root, mid, 0.075));
  d = min(d, boltSegment(p, mid, end, 0.065));
  d = min(d, boltSegment(p, mid, vec3(0.75, 1.15 + 0.2 * sin(t), -0.7), 0.045));
  d = min(d, boltSegment(p, mid, vec3(0.5, -1.2 + 0.25 * cos(t * 1.3), 0.8), 0.045));
  d = smin(d, sdSphere(p, root, 0.32), 0.45);
  d = smin(d, sdSphere(p, mid, 0.42), 0.45);
  d = smin(d, sdSphere(p, end, 0.34), 0.45);
  return d;
}
`;

const LIGHTNING_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float pulse = 0.72 + 0.28 * sin(uTime * 8.0 + p.x * 5.0 + p.y * 3.0);
  vec3 core = mix(uPaletteA, uPaletteB, smoothstep(-1.2, 1.2, p.x));
  return core * pulse + uPaletteC * pow(fresnel, 0.35) * 1.8;
}
`;

const BEAD_GRAPH_SDF = `
float bead(vec3 p, vec3 c, float r) {
  return sdSphere(p, c, r);
}

float edge(vec3 p, vec3 a, vec3 b) {
  return sdCapsule(p, a, b, 0.045);
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 a = vec3(-1.9, 0.65 + 0.12 * sin(t), 0.0);
  vec3 b = vec3(-0.65, -0.35 + 0.12 * cos(t * 0.9), 0.45);
  vec3 c = vec3(0.55, 0.62 + 0.1 * sin(t * 1.4), -0.32);
  vec3 dpt = vec3(1.85, -0.18 + 0.1 * cos(t * 1.2), 0.12);
  vec3 e = vec3(0.15, -1.12 + 0.12 * sin(t * 0.8), 0.38);
  float d = min(edge(p, a, b), edge(p, b, c));
  d = min(d, edge(p, c, dpt));
  d = min(d, edge(p, b, e));
  d = min(d, edge(p, e, dpt));
  d = smin(d, bead(p, a, 0.36), 0.26);
  d = smin(d, bead(p, b, 0.44), 0.3);
  d = smin(d, bead(p, c, 0.38), 0.28);
  d = smin(d, bead(p, dpt, 0.42), 0.3);
  d = smin(d, bead(p, e, 0.32), 0.26);
  return d;
}
`;

const BEAD_GRAPH_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float nodeGlow = smoothstep(0.35, 1.35, length(p.xy));
  vec3 bead = mix(uPaletteA, uPaletteB, nodeGlow);
  float signal = 0.5 + 0.5 * sin(8.0 * length(p.xy) - uTime * 5.0);
  return bead + uPaletteC * (0.2 + 0.7 * signal) * pow(fresnel, 0.55);
}
`;

const CRYSTAL_SDF = `
float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(t * 0.22);
  q.yz *= rot2(sin(t * 0.3) * 0.45);
  float core = sdOctahedron(q, 1.35 + 0.08 * sin(t * 1.7));
  float ring1 = sdTorus(p.xzy, vec2(1.9 + 0.08 * sin(t), 0.045));
  vec3 r = p;
  r.xy *= rot2(1.5708 + t * 0.18);
  float ring2 = sdTorus(r.yxz, vec2(1.55 + 0.06 * cos(t * 1.2), 0.038));
  float moonA = sdSphere(p, vec3(cos(t) * 2.4, sin(t * 0.7) * 0.8, sin(t) * 0.9), 0.22);
  float moonB = sdSphere(p, vec3(-cos(t * 0.8) * 2.0, cos(t * 0.6) * 0.9, -sin(t * 0.8) * 0.75), 0.18);
  float d = smin(core, ring1, 0.22);
  d = smin(d, ring2, 0.18);
  d = smin(d, moonA, 0.28);
  d = smin(d, moonB, 0.24);
  return d;
}
`;

const CRYSTAL_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float facets = pow(abs(dot(n, normalize(vec3(0.2, 0.9, 0.35)))), 2.0);
  vec3 base = mix(uPaletteA, uPaletteB, facets);
  vec3 prism = uPaletteC * (0.35 + 0.65 * sin(5.0 * p.z + uTime * 1.5));
  return base * 0.88 + prism * pow(fresnel, 0.45);
}
`;

const RIBBON_SDF = `
float ribbonSheetField(vec3 p, float phase, float lane, float thickness) {
  float x = p.x;
  float y = 0.42 * sin(x * 1.18 + phase) + 0.16 * sin(x * 2.7 - phase * 0.55 + lane);
  float z = lane + 0.34 * cos(x * 1.44 - phase * 0.72) + 0.08 * sin(x * 4.1 + phase);
  float twist = 0.62 * sin(x * 0.82 + phase);
  vec2 cross = vec2(p.y - y, p.z - z);
  cross *= rot2(twist);
  float sheet = abs(cross.x) - thickness;
  float width = abs(cross.y) - (0.28 + 0.08 * sin(x * 1.7 + phase));
  float bounds = max(abs(x) - 2.55, width);
  return max(sheet, bounds);
}

float pinchNode(vec3 p, float x, float phase) {
  vec3 c = vec3(
    x,
    0.42 * sin(x * 1.18 + phase),
    0.25 * cos(x * 1.44 - phase * 0.72)
  );
  vec3 q = p - c;
  q.x *= 1.45;
  q.yz *= rot2(phase * 0.35 + x);
  return sdTorus(q.xzy, vec2(0.24, 0.035));
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(0.22 * sin(t * 0.4));
  q.xz *= rot2(0.12 * cos(t * 0.35));
  float d = ribbonSheetField(q, t * 0.92, -0.38, 0.035);
  d = smin(d, ribbonSheetField(q, -t * 0.73 + 1.6, 0.0, 0.03), 0.11);
  d = smin(d, ribbonSheetField(q, t * 0.58 + 3.2, 0.42, 0.028), 0.1);
  d = smin(d, pinchNode(q, -1.12, t), 0.08);
  d = smin(d, pinchNode(q, 0.86, t + 2.4), 0.08);
  return d;
}
`;

const RIBBON_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float laminar = 0.5 + 0.5 * sin(p.x * 3.2 + p.z * 2.1 - uTime * 2.4);
  float shear = 0.5 + 0.5 * sin((p.y - p.z) * 8.0 + p.x * 1.4);
  vec3 liquid = mix(uPaletteA, uPaletteB, laminar);
  liquid = mix(liquid, uPaletteC, shear * 0.22);
  return liquid * (0.72 + 0.26 * laminar) + uPaletteC * pow(fresnel, 0.5) * 1.08;
}
`;

const AURORA_SHEETS_SDF = `
float auroraWave(vec2 xz, float phase) {
  float slow = sin(xz.x * 1.05 + phase) * 0.34;
  float fast = sin(xz.x * 2.28 - phase * 0.62 + xz.y * 1.7) * 0.14;
  float curtain = sin(xz.y * 3.4 + phase * 0.38) * 0.12;
  return slow + fast + curtain;
}

float plasmaCurtainSheet(vec3 p, float phase, float lift, float lane, float thickness) {
  float wave = auroraWave(p.xz + vec2(lane * 0.22, lane), phase) + lift;
  float ionFold = 0.028 * sin(p.x * 9.5 + phase) * sin((p.z - lane) * 6.0 - phase * 0.25);
  float sheet = abs(p.y - wave - ionFold) - thickness;
  float bounds = max(abs(p.x) - 2.85, abs(p.z - lane) - 0.52);
  float scallop = 0.018 * sin(p.x * 14.0 + p.z * 5.0 + phase);
  return max(sheet + scallop, bounds);
}

float fieldAlignedRib(vec3 p, float phase, float lane, float radius) {
  vec3 a = vec3(-2.55, auroraWave(vec2(-2.55, lane), phase) - 0.05, lane);
  vec3 b = vec3(0.0, auroraWave(vec2(0.0, lane), phase) + 0.18, lane + 0.08 * sin(phase));
  vec3 c = vec3(2.55, auroraWave(vec2(2.55, lane), phase) - 0.02, lane);
  return min(sdCapsule(p, a, b, radius), sdCapsule(p, b, c, radius * 0.82));
}

float ionKnot(vec3 p, float phase, float x, float lane) {
  vec3 c = vec3(x, auroraWave(vec2(x, lane), phase) + 0.12 * sin(phase + x), lane);
  return sdSphere(p, c, 0.08 + 0.025 * sin(phase * 1.7 + x));
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(0.08 * sin(t));
  q.xz *= rot2(0.04 * cos(t * 0.42));
  float d = plasmaCurtainSheet(q, t * 1.16, -0.08, -0.48, 0.028);
  d = smin(d, plasmaCurtainSheet(q, -t * 0.84 + 1.4, 0.18, 0.02, 0.026), 0.13);
  d = smin(d, plasmaCurtainSheet(q, t * 0.64 + 2.7, -0.28, 0.5, 0.024), 0.12);
  d = smin(d, fieldAlignedRib(q, t * 1.16, -0.48, 0.024), 0.07);
  d = smin(d, fieldAlignedRib(q, -t * 0.84 + 1.4, 0.02, 0.02), 0.06);
  d = smin(d, ionKnot(q, t * 1.2, -1.72, -0.48), 0.08);
  d = smin(d, ionKnot(q, t * 0.8 + 1.6, 0.35, 0.02), 0.08);
  d = smin(d, ionKnot(q, -t + 2.8, 1.86, 0.5), 0.08);
  return d;
}
`;

const AURORA_SHEETS_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float curtain = 0.5 + 0.5 * sin(p.x * 2.2 + p.z * 3.4 - uTime * 2.0);
  float striation = smoothstep(0.36, 0.5, abs(sin(p.x * 15.0 + p.z * 4.0 + uTime)));
  vec3 veil = mix(uPaletteA, uPaletteB, curtain);
  return veil * (0.64 + 0.18 * curtain + 0.28 * striation) + uPaletteC * pow(fresnel, 0.5);
}
`;

const CIRCUIT_GLASS_SDF = `
float sdBox(vec3 p, vec3 b) {
  vec3 q = abs(p) - b;
  return length(max(q, 0.0)) + min(max(q.x, max(q.y, q.z)), 0.0);
}

float traceLine(vec3 p, vec3 a, vec3 b, float r) {
  return sdCapsule(p, a, b, r);
}

float chip(vec3 p, vec3 c, vec3 b) {
  vec3 q = p - c;
  q.xz *= rot2(0.08 * sin(uTime * uSpeed + c.x));
  return sdBox(q, b);
}

float busTrace(vec3 p, float z, float y, float phase) {
  float t = uTime * uSpeed;
  vec3 a = vec3(-1.95, y, z + 0.08 * sin(t + phase));
  vec3 b = vec3(1.95, y, z + 0.08 * sin(t * 0.8 + phase));
  float d = traceLine(p, a, b, 0.024);
  d = smin(d, traceLine(p, vec3(-0.95, y + 0.01, z), vec3(-0.95, y + 0.01, z + 0.58), 0.018), 0.07);
  d = smin(d, traceLine(p, vec3(0.22, y + 0.01, z), vec3(0.22, y + 0.01, z - 0.52), 0.018), 0.07);
  d = smin(d, traceLine(p, vec3(1.18, y + 0.01, z), vec3(1.18, y + 0.01, z + 0.36), 0.016), 0.06);
  return d;
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(0.1 * sin(t * 0.5));
  q.xz *= rot2(0.04 * sin(t * 0.32));
  float plate = sdBox(q, vec3(2.24, 0.035, 1.08));
  float rim = abs(sdBox(q, vec3(2.34, 0.045, 1.18))) - 0.035;
  float d = plate;
  d = smin(d, rim, 0.08);
  d = smin(d, busTrace(q, -0.62, 0.045, 0.0), 0.08);
  d = smin(d, busTrace(q, 0.05, 0.05, 1.8), 0.08);
  d = smin(d, busTrace(q, 0.68, 0.047, 3.1), 0.08);
  d = smin(d, chip(q, vec3(-1.2, 0.105, 0.05), vec3(0.26, 0.055, 0.22)), 0.08);
  d = smin(d, chip(q, vec3(0.28, 0.11, -0.34), vec3(0.32, 0.06, 0.2)), 0.08);
  d = smin(d, chip(q, vec3(1.34, 0.102, 0.32), vec3(0.22, 0.052, 0.18)), 0.07);
  d = smin(d, sdSphere(q, vec3(-0.95, 0.12, -0.04), 0.085 + 0.02 * sin(t * 2.8)), 0.06);
  d = smin(d, sdSphere(q, vec3(0.22, 0.13, 0.12), 0.09 + 0.018 * sin(t * 3.2 + 1.4)), 0.06);
  d = smin(d, sdSphere(q, vec3(1.18, 0.12, 0.68), 0.075), 0.05);
  return d;
}
`;

const CIRCUIT_GLASS_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float trace = smoothstep(0.94, 1.0, abs(sin(p.x * 8.0 + p.z * 4.0 - uTime * 1.2)));
  float pulse = 0.5 + 0.5 * sin(p.x * 5.0 - p.z * 3.5 - uTime * 3.0);
  float glassGrid = smoothstep(0.48, 0.5, abs(sin(p.x * 5.5))) * 0.4 + smoothstep(0.48, 0.5, abs(sin(p.z * 5.5))) * 0.4;
  vec3 glass = mix(uPaletteA * 0.34, uPaletteB, clamp(trace + glassGrid, 0.0, 1.0));
  glass = mix(glass, uPaletteC, pulse * trace * 0.45);
  return glass * (0.72 + 0.22 * pulse) + uPaletteC * pow(fresnel, 0.42) * 1.18;
}
`;

const CORAL_AGENTS_SDF = `
float branch(vec3 p, vec3 a, vec3 b, float r) {
  return sdCapsule(p, a, b, r);
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xz *= rot2(0.16 * sin(t * 0.7));
  float d = branch(q, vec3(0.0, -1.35, 0.0), vec3(0.0, 1.25, 0.0), 0.09);
  for (int i = 0; i < 6; i++) {
    float fi = float(i);
    float a = fi * 1.0472 + 0.22 * sin(t + fi);
    float y = -0.85 + fi * 0.34;
    vec3 start = vec3(0.0, y, 0.0);
    vec3 end = vec3(cos(a) * (0.7 + 0.1 * sin(t + fi)), y + 0.38, sin(a) * (0.62 + 0.1 * cos(t + fi)));
    d = smin(d, branch(q, start, end, 0.055), 0.18);
    d = smin(d, sdSphere(q, end, 0.16 + 0.03 * sin(t * 1.7 + fi)), 0.16);
  }
  d = smin(d, sdSphere(q, vec3(0.0, 1.25, 0.0), 0.28), 0.24);
  return d;
}
`;

const CORAL_AGENTS_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float life = 0.5 + 0.5 * sin(p.y * 5.0 + length(p.xz) * 4.0 - uTime * 1.5);
  vec3 soft = mix(uPaletteA, uPaletteB, life);
  return soft * (0.7 + 0.24 * life) + uPaletteC * pow(fresnel, 0.58);
}
`;

const TOPO_STACK_SDF = `
float terrainHeight(vec2 xz, float phase) {
  vec2 q = xz;
  q *= rot2(0.18 * sin(phase * 0.4));
  float ridge = 0.36 * sin(q.x * 1.25 + phase) * cos(q.y * 0.92 - phase * 0.55);
  ridge += 0.18 * sin((q.x + q.y) * 2.1 - phase * 0.7);
  ridge += 0.08 * sin(length(q) * 5.0 - phase * 1.2);
  return ridge;
}

float contourIsoBand(vec3 p, float level, float phase) {
  float height = terrainHeight(p.xz, phase) + level;
  float band = abs(p.y - height) - 0.018;
  float bounds = max(abs(p.x) - 2.18, abs(p.z) - 1.24);
  float quant = smoothstep(0.36, 0.5, abs(sin((height + level) * 18.0)));
  return max(band - quant * 0.012, bounds);
}

float faultLine(vec3 p, float phase, float lane, float radius) {
  vec3 a = vec3(-2.05, terrainHeight(vec2(-2.05, lane), phase) - 0.12, lane);
  vec3 b = vec3(0.0, terrainHeight(vec2(0.0, lane + 0.18), phase) + 0.08, lane + 0.18);
  vec3 c = vec3(2.05, terrainHeight(vec2(2.05, lane - 0.08), phase) - 0.08, lane - 0.08);
  return min(sdCapsule(p, a, b, radius), sdCapsule(p, b, c, radius * 0.78));
}

float surveyPin(vec3 p, vec2 xz, float phase) {
  float h = terrainHeight(xz, phase);
  vec3 a = vec3(xz.x, h - 0.16, xz.y);
  vec3 b = vec3(xz.x, h + 0.34, xz.y);
  return min(sdCapsule(p, a, b, 0.018), sdSphere(p, b, 0.055));
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(0.12 * sin(t * 0.5));
  float d = 99.0;
  for (int i = 0; i < 8; i++) {
    float fi = float(i);
    float level = -0.76 + fi * 0.2;
    d = smin(d, contourIsoBand(q, level, t + fi * 0.37), 0.055);
  }
  d = smin(d, faultLine(q, t, -0.42, 0.026), 0.06);
  d = smin(d, faultLine(q, t + 1.8, 0.34, 0.022), 0.055);
  d = smin(d, surveyPin(q, vec2(-1.28, -0.46), t), 0.05);
  d = smin(d, surveyPin(q, vec2(0.56, 0.36), t + 1.2), 0.05);
  d = smin(d, surveyPin(q, vec2(1.42, -0.2), t + 2.0), 0.05);
  return d;
}
`;

const TOPO_STACK_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float contour = smoothstep(0.36, 0.5, abs(sin((p.y + length(p.xz) * 0.18) * 28.0)));
  float slope = pow(1.0 - abs(n.y), 1.4);
  vec3 paper = mix(uPaletteA, uPaletteB, contour);
  return paper * (0.72 + 0.2 * slope) + uPaletteC * (pow(fresnel, 0.74) + 0.16 * contour);
}
`;

const PETAL_ENGINE_SDF = `
float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(t * 0.22);
  float d = sdSphere(q, vec3(0.0), 0.36);
  for (int i = 0; i < 8; i++) {
    float fi = float(i);
    float a = fi * 0.785398;
    vec3 r = q;
    r.xy *= rot2(-a);
    vec3 petalCenter = vec3(0.92 + 0.08 * sin(t + fi), 0.0, 0.18 * sin(t * 0.7 + fi));
    vec3 petal = r - petalCenter;
    petal.x *= 0.55;
    petal.y *= 1.65;
    d = smin(d, sdSphere(petal, vec3(0.0), 0.42), 0.12);
  }
  return d;
}
`;

const PETAL_ENGINE_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float bloom = 0.5 + 0.5 * sin(atan(p.y, p.x) * 8.0 + uTime * 1.6);
  vec3 petal = mix(uPaletteA, uPaletteB, bloom);
  return petal * (0.76 + 0.18 * bloom) + uPaletteC * pow(fresnel, 0.5);
}
`;

const VORTEX_LENS_SDF = `
float angleDistance(float a, float b) {
  return abs(atan(sin(a - b), cos(a - b)));
}

vec3 vortexWarp(vec3 p, float phase, float strength) {
  float r = length(p.xy) + 0.08;
  float twist = strength / r + 0.28 * sin(p.z * 1.8 + phase);
  p.xy *= rot2(twist);
  p.z += 0.1 * sin(r * 4.2 - phase);
  return p;
}

float lensShell(vec3 p, float radius, float tube, float phase) {
  vec3 q = vortexWarp(p, phase, 0.32);
  q.yz *= rot2(0.18 * sin(phase));
  return sdTorus(q, vec2(radius + 0.04 * sin(phase), tube));
}

float causticArc(vec3 p, float radius, float tube, float phase, float width) {
  vec3 q = vortexWarp(p, phase, 0.24);
  float ring = sdTorus(q.xzy, vec2(radius, tube));
  float gate = angleDistance(atan(q.z, q.x), phase) - width;
  return max(ring, gate * 0.15);
}

float shearFin(vec3 p, float phase, float side) {
  vec3 a = vec3(-1.72, side * 0.44, -0.16);
  vec3 b = vec3(1.72, side * (0.18 + 0.12 * sin(phase)), 0.18);
  vec3 c = vec3(0.0, side * 0.92, 0.42 * sin(phase));
  return min(sdCapsule(p, a, c, 0.026), sdCapsule(p, c, b, 0.02));
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(t * 0.22);
  q.xz *= rot2(0.18 * sin(t));
  float d = lensShell(q, 0.78, 0.052, t);
  d = smin(d, lensShell(q.xzy, 1.18, 0.04, -t * 0.76 + 1.1), 0.1);
  d = smin(d, causticArc(q, 1.52, 0.024, t * 0.7, 1.35), 0.06);
  d = smin(d, causticArc(q, 1.88, 0.02, -t * 0.42 + 2.4, 1.0), 0.055);
  d = smin(d, shearFin(q, t, 1.0), 0.06);
  d = smin(d, shearFin(q, -t + 1.7, -1.0), 0.06);
  d = smin(d, sdSphere(vortexWarp(q, t, 0.42), vec3(0.0), 0.26), 0.18);
  return d;
}
`;

const VORTEX_LENS_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float swirl = 0.5 + 0.5 * sin(atan(p.y, p.x) * 6.0 + length(p) * 4.0 - uTime * 2.4);
  float caustic = smoothstep(0.38, 0.5, abs(sin(atan(p.z, p.x) * 5.0 + p.y * 2.6)));
  vec3 lens = mix(uPaletteA, uPaletteB, swirl);
  return lens * (0.66 + 0.2 * swirl + 0.28 * caustic) + uPaletteC * pow(fresnel, 0.3) * 1.25;
}
`;

const PRISM_TOWERS_SDF = `
float sdBox(vec3 p, vec3 b) {
  vec3 q = abs(p) - b;
  return length(max(q, 0.0)) + min(max(q.x, max(q.y, q.z)), 0.0);
}

float cityTower(vec3 p, vec2 xz, float h, float w, float phase) {
  vec3 q = p - vec3(xz.x, h * 0.5 - 1.18, xz.y);
  q.xz *= rot2(0.12 * sin(uTime * uSpeed * 0.45 + phase));
  float shaft = sdBox(q, vec3(w, h * 0.5, w * 0.64));
  float crown = sdBox(q - vec3(0.0, h * 0.5 + 0.06, 0.0), vec3(w * 0.72, 0.08, w * 0.5));
  float antenna = sdCapsule(q, vec3(0.0, h * 0.52, 0.0), vec3(0.0, h * 0.52 + 0.42, 0.0), w * 0.06);
  return smin(smin(shaft, crown, 0.05), antenna, 0.04);
}

float skyBridge(vec3 p, vec3 a, vec3 b, float r) {
  return sdCapsule(p, a, b, r);
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xz *= rot2(0.08 * sin(t * 0.38));
  float base = sdBox(q - vec3(0.0, -1.25, 0.0), vec3(2.35, 0.05, 1.1));
  float d = base;
  d = smin(d, cityTower(q, vec2(-1.35, -0.32), 1.42 + 0.12 * sin(t), 0.24, 0.0), 0.1);
  d = smin(d, cityTower(q, vec2(-0.62, 0.28), 2.28 + 0.12 * cos(t * 0.8), 0.28, 1.4), 0.12);
  d = smin(d, cityTower(q, vec2(0.18, -0.28), 1.86 + 0.16 * sin(t * 1.15), 0.22, 2.1), 0.1);
  d = smin(d, cityTower(q, vec2(0.88, 0.16), 2.64 + 0.11 * cos(t * 0.62), 0.2, 3.2), 0.1);
  d = smin(d, cityTower(q, vec2(1.48, -0.18), 1.2 + 0.08 * sin(t * 1.6), 0.16, 4.4), 0.08);
  d = smin(d, skyBridge(q, vec3(-0.62, 0.35, 0.28), vec3(0.88, 0.52, 0.16), 0.035), 0.06);
  d = smin(d, skyBridge(q, vec3(-1.35, -0.08, -0.32), vec3(0.18, 0.04, -0.28), 0.026), 0.055);
  d = smin(d, sdTorus((q - vec3(0.18, 0.5, -0.28)).xzy, vec2(0.52, 0.018)), 0.04);
  return d;
}
`;

const PRISM_TOWERS_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float floors = smoothstep(0.46, 0.5, abs(sin((p.y + 1.15) * 12.0)));
  float facet = pow(abs(dot(n, normalize(vec3(0.45, 0.78, 0.32)))), 1.9);
  float glass = 0.5 + 0.5 * sin(p.x * 2.4 - p.z * 3.1 + uTime * 0.8);
  vec3 city = mix(uPaletteA, uPaletteB, facet * 0.72 + glass * 0.22);
  city = mix(city, uPaletteC, floors * 0.28);
  return city * (0.7 + 0.22 * facet) + uPaletteC * pow(fresnel, 0.42) * 1.12;
}
`;

const GYROID_FIELD_SDF = `
float gyroid(vec3 p) {
  return dot(sin(p), cos(p.zxy));
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(0.18 * sin(t * 0.7));
  q.yz *= rot2(t * 0.11);
  float lattice = abs(gyroid(q * 2.28 + vec3(t * 0.42, -t * 0.18, t * 0.27))) - 0.23;
  float shell = sdSphere(p, vec3(0.0), 2.08 + 0.04 * sin(t * 1.5));
  float core = sdSphere(p, vec3(0.0), 0.48 + 0.06 * sin(t * 2.0));
  return smin(max(lattice * 0.42, shell), core, 0.18);
}
`;

const GYROID_FIELD_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float contour = 0.5 + 0.5 * sin((p.x + p.y - p.z) * 5.4 + uTime * 1.6);
  vec3 mineral = mix(uPaletteA, uPaletteB, contour);
  return mineral * (0.7 + 0.24 * contour) + uPaletteC * pow(fresnel, 0.46);
}
`;

const LORENZ_THREADS_SDF = `
#if DETAIL >= 2
#define LORENZ_DRAW LORENZ_TRAIL_POINTS
#else
#define LORENZ_DRAW 18
#endif

uniform vec3 uAttractorTrail[LORENZ_TRAIL_POINTS];

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(0.14 * sin(t * 0.4));
  float d = 99.0;
  for (int i = 0; i < LORENZ_DRAW - 1; i++) {
    float fi = float(i);
    float taper = 1.0 - fi / float(LORENZ_DRAW);
    vec3 a = uAttractorTrail[i];
    vec3 b = uAttractorTrail[i + 1];
    d = smin(d, sdCapsule(q, a, b, 0.03 + 0.05 * taper), 0.1);
  }
  d = smin(d, sdSphere(q, uAttractorTrail[0], 0.13), 0.1);
  return d;
}
`;

const LORENZ_THREADS_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float head = 1.0 - smoothstep(0.0, 1.1, length(p - uAttractorTrail[0]));
  float orbit = 0.5 + 0.5 * sin(length(p) * 6.0 + atan(p.y, p.x) * 3.0 - uTime * 1.8);
  vec3 line = mix(uPaletteA, uPaletteB, orbit);
  line = mix(line, uPaletteC, head * 0.55);
  return line * (0.66 + 0.28 * orbit + 0.4 * head) + uPaletteC * pow(fresnel, 0.36) * 1.18;
}
`;

const LORENZ_TRAIL_POINTS = 28;
const LORENZ_SIGMA = 10;
const LORENZ_RHO = 28;
const LORENZ_BETA = 8 / 3;

function createLorenzDynamics() {
  const trail = new Float32Array(LORENZ_TRAIL_POINTS * 3);
  const state = { x: 0.42, y: 0.98, z: 24.6, warmed: false, accumulator: 0 };

  function step(h) {
    const { x, y, z } = state;
    const dx = LORENZ_SIGMA * (y - x);
    const dy = x * (LORENZ_RHO - z) - y;
    const dz = x * y - LORENZ_BETA * z;
    state.x = x + dx * h;
    state.y = y + dy * h;
    state.z = z + dz * h;
  }

  function pushSample() {
    for (let i = LORENZ_TRAIL_POINTS - 1; i > 0; i -= 1) {
      trail[i * 3] = trail[(i - 1) * 3];
      trail[i * 3 + 1] = trail[(i - 1) * 3 + 1];
      trail[i * 3 + 2] = trail[(i - 1) * 3 + 2];
    }
    trail[0] = state.x * 0.082;
    trail[1] = (state.z - LORENZ_RHO) * 0.066;
    trail[2] = state.y * 0.062;
  }

  // Trail samples are spaced by simulated time, not frames, so the ribbon
  // spans most of a lobe orbit (~0.9 Lorenz time units) at any frame rate.
  const SAMPLE_INTERVAL = 0.06;
  let sampleClock = 0;

  return {
    uniforms: { uAttractorTrail: { type: "vec3[]", value: trail } },
    tick(dt, speed) {
      const h = 0.004;
      if (!state.warmed) {
        state.warmed = true;
        for (let i = 0; i < 1200; i += 1) {
          step(h);
          sampleClock += h;
          if (sampleClock >= SAMPLE_INTERVAL) {
            sampleClock = 0;
            pushSample();
          }
        }
      }
      state.accumulator += Math.min(dt, 0.05) * Math.max(speed, 0.001) * 0.9;
      let steps = Math.min(36, Math.floor(state.accumulator / h));
      state.accumulator -= steps * h;
      while (steps > 0) {
        step(h);
        sampleClock += h;
        if (sampleClock >= SAMPLE_INTERVAL) {
          sampleClock = 0;
          pushSample();
        }
        steps -= 1;
      }
    },
  };
}

const VORONOI_CELLS_SDF = `
vec3 voronoiSite(vec3 cell, float t) {
  vec3 h = fract(sin(vec3(
    dot(cell, vec3(127.1, 311.7, 74.7)),
    dot(cell, vec3(269.5, 183.3, 246.1)),
    dot(cell, vec3(113.5, 271.9, 124.6))
  )) * 43758.5453);
  return cell + 0.5 + 0.36 * sin(t * (0.35 + 0.65 * h) + h * 6.2831853);
}

vec2 voronoiF1F2(vec3 p, float t) {
  vec3 base = floor(p);
  float f1 = 8.0;
  float f2 = 8.0;
  for (int x = -1; x <= 1; x++) {
    for (int y = -1; y <= 1; y++) {
      for (int z = -1; z <= 1; z++) {
        vec3 site = voronoiSite(base + vec3(float(x), float(y), float(z)), t);
        float dist = length(p - site);
        if (dist < f1) {
          f2 = f1;
          f1 = dist;
        } else if (dist < f2) {
          f2 = dist;
        }
      }
    }
  }
  return vec2(f1, f2);
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(0.12 * sin(t * 0.38));
  q.xz *= rot2(0.09 * cos(t * 0.3));
  vec2 f = voronoiF1F2(q * 1.35, t);
  float walls = (f.y - f.x) * 0.5 - 0.052;
  float nuclei = f.x - 0.17;
  float d = min(walls, nuclei) / 1.35;
  return max(d, sdSphere(p, vec3(0.0), 2.35));
}
`;

const VORONOI_CELLS_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(0.12 * sin(t * 0.38));
  q.xz *= rot2(0.09 * cos(t * 0.3));
  vec2 f = voronoiF1F2(q * 1.35, t);
  float edge = 1.0 - smoothstep(0.0, 0.24, f.y - f.x);
  float nucleus = 1.0 - smoothstep(0.1, 0.32, f.x);
  vec3 glass = mix(uPaletteA, uPaletteB, clamp(f.x * 0.85, 0.0, 1.0));
  glass = mix(glass, uPaletteC, nucleus * 0.4);
  return glass * (0.6 + 0.32 * edge) + uPaletteC * (edge * 0.34 + pow(fresnel, 0.5) * 0.8);
}
`;

const WAVE_INTERFERENCE_SDF = `
float waveSource(vec3 p, vec3 c, float t) {
  return sin(length(p - c) * 5.2 - t * 2.6);
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xz *= rot2(0.16 * sin(t * 0.45));
  float field = waveSource(q, vec3(-1.25, 0.0, 0.2), t)
    + waveSource(q, vec3(1.15, 0.25, -0.1), t * 0.92)
    + waveSource(q, vec3(0.05, -0.75, 0.8), t * 1.15);
  float sheet = abs(field) - 0.28;
  float bound = sdSphere(p, vec3(0.0), 2.18);
  return max(sheet * 0.28, bound);
}
`;

const WAVE_INTERFERENCE_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float phase = 0.5 + 0.5 * sin(length(p.xy) * 7.2 - uTime * 2.2);
  vec3 wave = mix(uPaletteA, uPaletteB, phase);
  return wave * (0.68 + 0.28 * phase) + uPaletteC * pow(fresnel, 0.42);
}
`;

const KALEIDO_FOLD_SDF = `
vec3 foldSpace(vec3 p) {
  p.xy *= rot2(0.18 * sin(uTime * uSpeed));
  for (int i = 0; i < 5; i++) {
    p.xy = abs(p.xy);
    p.xy -= vec2(0.52, 0.34);
    p.xy *= rot2(1.0472);
  }
  return p;
}

float heroSDF(vec3 p) {
  vec3 q = foldSpace(p);
  float d = sdSphere(q, vec3(0.0), 0.36);
  d = smin(d, sdTorus(q.xzy, vec2(0.62, 0.055)), 0.12);
  d = smin(d, sdOctahedron(q, 0.45), 0.09);
  return max(d, sdSphere(p, vec3(0.0), 2.32));
}
`;

const KALEIDO_FOLD_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float facet = 0.5 + 0.5 * sin(atan(p.y, p.x) * 12.0 + length(p) * 4.0 + uTime * 1.4);
  vec3 fold = mix(uPaletteA, uPaletteB, facet);
  return fold * (0.72 + 0.18 * facet) + uPaletteC * pow(fresnel, 0.38);
}
`;

const REACTION_BANDS_SDF = `
float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(0.12 * sin(t));
  float r = length(q);
  float reaction = sin(r * 8.0 - t * 2.0)
    + 0.55 * sin((q.x - q.y) * 5.4 + t * 1.4)
    + 0.35 * sin((q.z + q.y) * 7.0 - t * 1.1);
  float bands = abs(reaction) - 0.38;
  float shell = abs(r - 1.42) - 0.45;
  return max(bands * 0.24, shell);
}
`;

const REACTION_BANDS_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float chemical = 0.5 + 0.5 * sin(length(p) * 10.0 + p.x * 2.5 - uTime * 2.0);
  vec2 simUv = clamp(p.xy * vec2(0.21, 0.3) + 0.5, 0.0, 1.0);
  float grown = texture2D(tSimulation, simUv).g;
  float turing = smoothstep(0.1, 0.3, grown);
  float band = mix(chemical, turing, uSimulationMix * 0.85);
  vec3 tone = mix(uPaletteA, uPaletteB, band);
  tone = mix(tone, uPaletteC, turing * uSimulationMix * 0.3);
  return tone * (0.7 + 0.22 * band) + uPaletteC * pow(fresnel, 0.5);
}
`;

const LISSAJOUS_KNOT_SDF = `
#if DETAIL >= 2
#define KNOT_SEGS 13
#else
#define KNOT_SEGS 9
#endif

vec3 knotPoint(float s, float t) {
  return vec3(
    sin(s * 3.0 + t * 0.35) * 1.45,
    sin(s * 4.0 + 1.1 - t * 0.2) * 0.78,
    cos(s * 5.0 - t * 0.28) * 0.92
  );
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(t * 0.1);
  float d = 99.0;
  for (int i = 0; i < KNOT_SEGS; i++) {
    float a = float(i) * (6.2831853 / float(KNOT_SEGS));
    float b = float(i + 1) * (6.2831853 / float(KNOT_SEGS));
    d = smin(d, sdCapsule(q, knotPoint(a, t), knotPoint(b, t), 0.06), 0.1);
  }
  return d;
}
`;

const LISSAJOUS_KNOT_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float knot = 0.5 + 0.5 * sin(atan(p.z, p.x) * 5.0 + p.y * 6.0 - uTime * 2.1);
  vec3 strand = mix(uPaletteA, uPaletteB, knot);
  return strand * (0.72 + 0.22 * knot) + uPaletteC * pow(fresnel, 0.33) * 1.15;
}
`;

const EVENT_HORIZON_REFINED_SDF = `
float angleDistance(float a, float b) {
  return abs(atan(sin(a - b), cos(a - b)));
}

vec3 lensWarp(vec3 p, float t) {
  float r = length(p.xz) + 0.001;
  p.xz *= rot2(t * 0.18 + 0.58 / (r + 0.34));
  p.xy *= rot2(0.11 * sin(t * 0.4 + r * 1.7));
  return p;
}

float ergosphereVoid(vec3 p, float t) {
  vec3 q = p;
  q.yz *= rot2(0.36 + 0.05 * sin(t * 0.7));
  q.xy *= rot2(0.08 * cos(t * 0.4));
  return sdSphere(q, vec3(0.0), 0.45);
}

float photonRing(vec3 p, float t) {
  vec3 q = p;
  q.yz *= rot2(0.5);
  float a = atan(q.z, q.x);
  q.y += 0.035 * sin(a * 5.0 - t * 2.1);
  return sdTorus(q.xzy, vec2(0.75 + 0.018 * sin(t * 1.3), 0.025));
}

float accretionRibbon(vec3 p, float radius, float tube, float phase, float width, float tilt) {
  vec3 q = p;
  q.yz *= rot2(tilt);
  float a = atan(q.z, q.x);
  q.y += 0.09 * sin(a * 2.0 - phase) + 0.035 * sin(a * 7.0 + phase);
  float ring = sdTorus(q.xzy, vec2(radius + 0.035 * sin(a * 3.0 + phase), tube));
  float gate = angleDistance(a, phase * 0.21) - width;
  return max(ring, gate * 0.12);
}

float lensingBand(vec3 p, float radius, float y, float phase) {
  vec3 q = p;
  q.yz *= rot2(0.26 * sin(phase));
  q.y -= y + 0.04 * sin(atan(q.z, q.x) * 2.0 + phase);
  return sdTorus(q.xzy, vec2(radius, 0.018));
}

float polarJet(vec3 p, float polarity, float t) {
  vec3 q = p;
  q.xz *= rot2(0.18 * sin(t + polarity));
  vec3 a = vec3(0.0, polarity * 0.5, 0.0);
  vec3 m = vec3(0.045 * sin(t * 1.2 + polarity), polarity * 0.98, 0.045 * cos(t * 1.1));
  vec3 b = vec3(0.09 * sin(t * 0.9 + polarity), polarity * 1.5, 0.09 * cos(t * 0.8));
  float d = sdCapsule(q, a, m, 0.024);
  d = min(d, sdCapsule(q, m, b, 0.013));
  vec3 c = vec3(0.2 * sin(t + polarity), polarity * 1.12, 0.2 * cos(t * 1.1));
  d = min(d, sdCapsule(q, a, c, 0.011));
  return d;
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = lensWarp(p, t);
  float d = ergosphereVoid(q, t);
  d = min(d, photonRing(q, t));
  d = smin(d, accretionRibbon(q, 1.12, 0.038, t * 1.3, 2.28, 0.5), 0.06);
  d = smin(d, accretionRibbon(q, 1.48, 0.032, -t * 0.92 + 2.2, 1.35, 0.58), 0.055);
  d = smin(d, accretionRibbon(q, 1.84, 0.022, t * 0.48 - 1.1, 0.9, 0.42), 0.05);
  d = smin(d, lensingBand(q, 1.02, 0.18, t), 0.045);
  d = smin(d, lensingBand(q, 1.82, -0.16, -t * 0.7), 0.045);
  d = smin(d, polarJet(q, 1.0, t), 0.04);
  d = smin(d, polarJet(q, -1.0, t + 1.7), 0.04);
  return d;
}
`;

const EVENT_HORIZON_REFINED_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float t = uTime * uSpeed;
  float r = length(p.xz);
  float a = atan(p.z, p.x);
  float horizon = 1.0 - smoothstep(0.36, 0.58, length(p));
  float photon = exp(-abs(r - 0.75) * 16.0);
  float disk = exp(-abs(r - 1.34) * 4.3) * (1.0 - smoothstep(0.55, 1.18, abs(p.y)));
  float lens = exp(-abs(abs(p.y) - 0.16) * 8.0) * smoothstep(0.72, 2.05, r);
  float jet = smoothstep(0.62, 1.95, abs(p.y)) * (1.0 - smoothstep(0.0, 0.48, r));
  float doppler = 0.5 + 0.5 * sin(a * 3.0 - t * 2.4 + r * 4.8);
  vec3 heat = mix(uPaletteA, uPaletteB, smoothstep(0.65, 2.0, r));
  vec3 ringLight = heat * (0.24 + photon * 1.15 + disk * (0.42 + doppler * 0.74));
  vec3 blueShift = uPaletteC * (lens * 0.3 + jet * 0.48 + pow(fresnel, 0.34) * 0.7);
  vec3 shadow = vec3(0.006, 0.005, 0.01);
  return mix(ringLight + blueShift, shadow, horizon * 0.92);
}
`;

const MAGNETIC_FILAMENTS_REFINED_SDF = `
#if DETAIL >= 2
#define FLUX_SEGS 8
#define ALFVEN_KNOTS 4
#else
#define FLUX_SEGS 5
#define ALFVEN_KNOTS 2
#endif

vec3 fieldLinePoint(float s, float phase, float polarity, float lane) {
  float x = mix(-2.18, 2.18, s);
  float envelope = sin(s * 3.14159);
  float theta = lane * 2.0944 + phase * 0.45 + s * 5.2;
  float y = polarity * (0.16 + envelope * (0.72 + 0.1 * sin(lane + phase))) + 0.07 * sin(s * 12.0 + phase);
  float z = envelope * (0.42 * cos(theta) + 0.2 * sin(theta * 1.7));
  return vec3(x, y, z);
}

float fluxRope(vec3 p, float phase, float polarity, float lane, float radius) {
  float d = 99.0;
  for (int i = 0; i < FLUX_SEGS; i++) {
    float s0 = float(i) / float(FLUX_SEGS);
    float s1 = float(i + 1) / float(FLUX_SEGS);
    vec3 a = fieldLinePoint(s0, phase, polarity, lane);
    vec3 b = fieldLinePoint(s1, phase, polarity, lane);
    d = min(d, sdCapsule(p, a, b, radius));
  }
  return d;
}

float currentLoop(vec3 p, vec3 c, float phase, float radius) {
  vec3 q = p - c;
  q.xy *= rot2(0.2 * sin(phase));
  q.yz *= rot2(0.44 + 0.18 * cos(phase));
  return sdTorus(q.xzy, vec2(radius + 0.025 * sin(phase), 0.017));
}

float reconnectionSheet(vec3 p, float phase) {
  vec3 q = p;
  q.xy *= rot2(0.28 + 0.08 * sin(phase));
  float ripple = 0.08 * sin(q.x * 3.0 + phase) * cos(q.y * 5.0 - phase);
  float sheet = abs(q.z + ripple) - 0.014;
  float strips = 0.42 - abs(sin(q.x * 6.5 - phase * 1.2));
  float bounds = max(abs(q.x) - 1.15, abs(q.y) - 0.3);
  return max(max(sheet, strips * 0.12), bounds);
}

float polarityCore(vec3 p, float polarity, float phase) {
  vec3 c = vec3(polarity * 1.18, polarity * 0.12, 0.0);
  float core = sdSphere(p, c, 0.18);
  float halo = currentLoop(p, c, phase + polarity, 0.28);
  return min(core, halo);
}

float alfvenKnot(vec3 p, float phase, float slot) {
  vec3 c = vec3(-0.86 + slot * 0.58, 0.16 * sin(phase + slot), 0.24 * cos(phase * 0.7 + slot));
  return sdOctahedron(p - c, 0.075 + 0.018 * sin(phase + slot));
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xz *= rot2(0.12 * sin(t * 0.5));
  float d = fluxRope(q, t, 1.0, 0.0, 0.032);
  d = smin(d, fluxRope(q, t + 1.2, -1.0, 1.0, 0.03), 0.055);
  d = smin(d, fluxRope(q, t + 2.4, 1.0, 2.0, 0.026), 0.052);
  d = smin(d, fluxRope(q, t + 3.4, -1.0, 1.5, 0.023), 0.05);
  d = smin(d, reconnectionSheet(q, t), 0.042);
  d = smin(d, polarityCore(q, -1.0, t), 0.08);
  d = smin(d, polarityCore(q, 1.0, t + 1.7), 0.08);
  d = smin(d, currentLoop(q, vec3(0.0), t * 0.8, 0.64), 0.045);
  for (int i = 0; i < ALFVEN_KNOTS; i++) {
    d = smin(d, alfvenKnot(q, t, float(i)), 0.04);
  }
  return d;
}
`;

const MAGNETIC_FILAMENTS_REFINED_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float t = uTime * uSpeed;
  float polarity = 0.5 + 0.5 * sin(p.x * 2.7 - p.y * 4.5 + t);
  float current = 0.5 + 0.5 * sin(length(p.yz) * 9.0 + p.x * 2.3 - t * 3.0);
  float sheet = exp(-abs(p.z) * 7.5) * smoothstep(1.5, 0.05, abs(p.x));
  vec3 plasma = mix(uPaletteA, uPaletteB, polarity);
  plasma = mix(plasma, uPaletteC, current * 0.28 + sheet * 0.2);
  return plasma * (0.52 + 0.3 * current + 0.1 * sheet) + uPaletteC * pow(fresnel, 0.38) * 0.92;
}
`;

const DATA_RAIN_REFINED_SDF = `
#if DETAIL >= 2
#define RAIN_STRIDE 1
#define PACKET_SEGS 5
#else
#define RAIN_STRIDE 2
#define PACKET_SEGS 3
#endif

float sdBox3(vec3 p, vec3 b) {
  vec3 q = abs(p) - b;
  return length(max(q, 0.0)) + min(max(q.x, max(q.y, q.z)), 0.0);
}

float laneX(float lane) {
  return -2.1 + lane * 0.6;
}

float laneZ(float lane, float t) {
  return 0.26 * sin(lane * 1.37 + t * 0.12);
}

float packetLane(vec3 p, float lane, float t) {
  float x = laneX(lane);
  float z = laneZ(lane, t);
  float d = 99.0;
  for (int i = 0; i < PACKET_SEGS; i++) {
    float fi = float(i);
    float y = -1.45 + fi * (3.6 / float(PACKET_SEGS)) + 0.12 * sin(t * (0.6 + lane * 0.04) + fi + lane);
    vec3 a = vec3(x + 0.035 * sin(y * 3.0 + lane), y - 0.18, z);
    vec3 b = vec3(x - 0.025 * cos(y * 2.1 + lane), y + 0.16, z + 0.035 * sin(t + fi));
    d = min(d, sdCapsule(p, a, b, 0.012));
  }
  return d;
}

float fallingPacket(vec3 p, float lane, float phase) {
  float t = uTime * uSpeed;
  float speed = 0.62 + lane * 0.035;
  float y = mod(t * speed + phase, 3.12) - 1.56;
  vec3 c = vec3(laneX(lane) + 0.04 * sin(y * 2.6 + phase), y, laneZ(lane, t));
  vec3 q = p - c;
  q.xy *= rot2(0.18 * sin(phase) + y * 0.5);
  float core = sdBox3(q, vec3(0.075, 0.11, 0.026));
  float tail = sdCapsule(q, vec3(0.0, 0.08, 0.0), vec3(0.0, 0.34, 0.0), 0.014);
  return min(core, tail);
}

float glyphShard(vec3 p, float lane, float slot, float phase) {
  float t = uTime * uSpeed;
  float x = laneX(lane) + 0.12 * sin(slot + phase);
  float y = -1.18 + slot * 0.58 + 0.08 * sin(t * 0.7 + lane + slot);
  float z = laneZ(lane, t) + 0.04 * cos(slot + phase);
  vec3 q = p - vec3(x, y, z);
  q.xy *= rot2(phase + slot);
  float barA = sdBox3(q, vec3(0.1, 0.012, 0.014));
  float barB = sdBox3(q.yxz, vec3(0.085, 0.012, 0.014));
  return min(barA, barB);
}

float parityGate(vec3 p, float lane, float phase) {
  float t = uTime * uSpeed;
  vec3 c = vec3(laneX(lane), 0.02 * sin(phase + t), laneZ(lane, t));
  vec3 q = p - c;
  q.xy *= rot2(0.785398 + 0.12 * sin(phase));
  float frame = abs(sdBox3(q, vec3(0.16, 0.16, 0.018))) - 0.018;
  float bit = sdOctahedron(q - vec3(0.0, 0.0, 0.035), 0.05);
  return min(frame, bit);
}

float diagonalTelemetryRail(vec3 p, float phase) {
  vec3 a = vec3(-2.34, -1.16 + 0.06 * sin(phase), -0.48);
  vec3 b = vec3(2.34, 1.18 + 0.05 * cos(phase), 0.48);
  return sdCapsule(p, a, b, 0.014);
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xz *= rot2(0.035 * sin(t * 0.35));
  float d = 99.0;
  for (int i = 0; i < 8; i += RAIN_STRIDE) {
    float lane = float(i);
    d = min(d, packetLane(q, lane, t));
    d = smin(d, fallingPacket(q, lane, lane * 0.41), 0.045);
    d = smin(d, glyphShard(q, lane, 0.0, lane * 0.7), 0.028);
    d = smin(d, glyphShard(q, lane, 1.0, lane * 0.9 + t * 0.25), 0.028);
    d = smin(d, parityGate(q, lane, lane * 0.62), 0.035);
  }
  d = smin(d, diagonalTelemetryRail(q, t), 0.036);
  d = smin(d, diagonalTelemetryRail(q.yxz, t + 2.1), 0.032);
  return d;
}
`;

const DATA_RAIN_REFINED_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float t = uTime * uSpeed;
  float scan = smoothstep(0.06, 0.92, fract((p.y + t * 0.72) * 5.6));
  float packet = smoothstep(0.36, 0.48, abs(sin(p.x * 9.0 + p.y * 13.0 - t * 2.4)));
  float parity = smoothstep(0.42, 0.52, abs(sin(p.x * 13.0 + p.z * 8.0 - t * 1.8)));
  vec3 signal = mix(uPaletteA, uPaletteB, scan);
  signal = mix(signal, uPaletteC, parity * 0.34 + packet * 0.18);
  return signal * (0.56 + 0.28 * scan + 0.22 * packet) + uPaletteC * pow(fresnel, 0.4) * 0.72;
}
`;

export const PHYSIC_KERNEL_MARKERS = [
  "barycentricMass",
  "orbitalTrail",
  "lagrangePoint",
  "membraneHeight",
  "springAnchor",
  "strainLine",
  "quasiWave",
  "phasonShift",
  "braggNode",
  "ergosphereVoid",
  "photonRing",
  "lensingBand",
  "accretionRibbon",
  "fieldLinePoint",
  "currentLoop",
  "polarityCore",
  "packetLane",
  "parityGate",
  "diagonalTelemetryRail",
  "voronoiSite",
  "voronoiF1F2",
  "uAttractorTrail",
  "createLorenzDynamics",
];

const GRAVITY_WELL_SDF = `
vec3 barycentricMass(float index, float t) {
  float a = index * 2.399963 + t * (0.32 + index * 0.035);
  float r = 0.58 + 0.22 * sin(index * 1.7 + t * 0.18);
  return vec3(cos(a) * r * (1.0 + index * 0.13), sin(a * 0.74) * 0.46, sin(a) * r);
}

float orbitalTrail(vec3 p, float radius, float tilt, float phase) {
  vec3 q = p;
  q.yz *= rot2(tilt);
  q.xz *= rot2(phase);
  return sdTorus(q.xzy, vec2(radius, 0.018));
}

float lagrangePoint(vec3 p, vec3 a, vec3 b, float slot) {
  vec3 c = mix(a, b, slot);
  c += normalize(c + vec3(0.001, 0.002, 0.003)) * 0.22;
  return sdOctahedron(p - c, 0.09);
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(0.08 * sin(t * 0.3));
  q.xz *= rot2(0.14 * cos(t * 0.22));
  float d = sdSphere(q, vec3(0.0), 0.22);
  d = smin(d, orbitalTrail(q, 0.92, 0.48, t * 0.24), 0.055);
  d = smin(d, orbitalTrail(q, 1.42, -0.32, -t * 0.16), 0.055);
  d = smin(d, orbitalTrail(q, 1.88, 0.74, t * 0.11 + 1.2), 0.05);
  for (int i = 0; i < 5; i++) {
    float fi = float(i);
    vec3 a = barycentricMass(fi, t);
    vec3 b = barycentricMass(fi + 1.0, t);
    d = smin(d, sdSphere(q, a, 0.13 + 0.025 * sin(t + fi)), 0.12);
    d = smin(d, sdCapsule(q, a, b, 0.018), 0.055);
    d = smin(d, lagrangePoint(q, a, b, 0.38 + 0.08 * sin(fi)), 0.055);
  }
  return d;
}
`;

const GRAVITY_WELL_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float orbit = 0.5 + 0.5 * sin(length(p.xz) * 8.4 - uTime * 2.0 + atan(p.z, p.x) * 2.0);
  float gravity = exp(-length(p) * 0.78);
  vec3 mass = mix(uPaletteA, uPaletteB, orbit);
  mass = mix(mass, uPaletteC, gravity * 0.42);
  return mass * (0.66 + orbit * 0.28 + gravity * 0.22) + uPaletteC * pow(fresnel, 0.34) * 1.2;
}
`;

const MEMBRANE_MODES_SDF = `
float membraneHeight(vec2 xz, float t) {
  float sag = -0.22 * (1.0 - smoothstep(0.0, 2.7, length(xz)));
  float modeA = 0.18 * sin(xz.x * 2.3 + t * 1.2) * cos(xz.y * 1.7 - t * 0.58);
  float modeB = 0.08 * sin((xz.x + xz.y) * 4.1 - t * 1.7);
  float modeC = 0.055 * cos(length(xz) * 7.2 - t * 2.2);
  return sag + modeA + modeB + modeC;
}

float springAnchor(vec3 p, vec2 xz, float t) {
  float h = membraneHeight(xz, t);
  vec3 a = vec3(xz.x, h - 0.62, xz.y);
  vec3 b = vec3(xz.x, h + 0.18, xz.y);
  return min(sdCapsule(p, a, b, 0.018), sdSphere(p, b, 0.07));
}

float strainLine(vec3 p, float lane, float t) {
  float x = p.x;
  float z = lane + 0.08 * sin(x * 1.8 + t);
  float h = membraneHeight(vec2(x, z), t);
  vec3 q = p - vec3(0.0, h, z);
  float sheet = abs(q.y) - 0.018;
  float rail = abs(q.z) - 0.018;
  float bounds = abs(x) - 2.25;
  return max(max(sheet, rail), bounds);
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(0.12 * sin(t * 0.42));
  q.xz *= rot2(0.06 * cos(t * 0.34));
  float membrane = abs(q.y - membraneHeight(q.xz, t)) - 0.026;
  membrane = max(membrane, max(abs(q.x) - 2.35, abs(q.z) - 1.22));
  float d = membrane;
  d = smin(d, strainLine(q, -0.62, t), 0.045);
  d = smin(d, strainLine(q, 0.0, t + 1.1), 0.045);
  d = smin(d, strainLine(q, 0.62, t + 2.2), 0.045);
  d = smin(d, springAnchor(q, vec2(-2.05, -0.95), t), 0.05);
  d = smin(d, springAnchor(q, vec2(2.05, -0.95), t), 0.05);
  d = smin(d, springAnchor(q, vec2(-2.05, 0.95), t), 0.05);
  d = smin(d, springAnchor(q, vec2(2.05, 0.95), t), 0.05);
  return d;
}
`;

const MEMBRANE_MODES_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float tension = 0.5 + 0.5 * sin(p.x * 3.0 + p.z * 4.2 - uTime * 1.6);
  float slope = pow(1.0 - abs(n.y), 1.25);
  vec3 cloth = mix(uPaletteA, uPaletteB, tension);
  cloth = mix(cloth, uPaletteC, slope * 0.32);
  return cloth * (0.68 + 0.24 * tension + 0.18 * slope) + uPaletteC * pow(fresnel, 0.48);
}
`;

const QUASICRYSTAL_FIELD_SDF = `
float phasonShift(vec2 p, float t) {
  return 0.28 * sin(p.x * 0.72 + t * 0.35) + 0.18 * cos(p.y * 0.66 - t * 0.22);
}

float quasiWave(vec2 p, float t) {
  float sum = 0.0;
  for (int i = 0; i < 5; i++) {
    float fi = float(i);
    float a = fi * 1.256637 + phasonShift(p, t) * 0.24;
    vec2 dir = vec2(cos(a), sin(a));
    sum += cos(dot(p, dir) * 5.2 + t * (0.42 + fi * 0.03));
  }
  return sum / 5.0;
}

float penroseBand(vec3 p, float t, float offset) {
  float wave = quasiWave(p.xy + vec2(offset, -offset * 0.37), t);
  float layer = p.z + 0.18 * sin(length(p.xy) * 1.6 - t * 0.5 + offset);
  float band = abs(wave) - 0.31;
  return max(band * 0.28, abs(layer) - 0.08);
}

float braggNode(vec3 p, float slot, float t) {
  float a = slot * 2.399963 + t * 0.12;
  float r = 0.55 + 0.24 * sin(slot * 1.7);
  vec3 c = vec3(cos(a) * r * 1.8, sin(a * 1.7) * 0.58, sin(a) * r);
  return sdSphere(p, c, 0.08 + 0.018 * sin(t + slot));
}

float heroSDF(vec3 p) {
  float t = uTime * uSpeed;
  vec3 q = p;
  q.xy *= rot2(0.08 * sin(t * 0.24));
  q.yz *= rot2(0.12 * cos(t * 0.18));
  float d = penroseBand(q, t, 0.0);
  d = smin(d, penroseBand(q.xzy, -t * 0.72, 1.7), 0.08);
  for (int i = 0; i < 7; i++) {
    d = smin(d, braggNode(q, float(i), t), 0.07);
  }
  return max(d, sdSphere(q, vec3(0.0), 2.38));
}
`;

const QUASICRYSTAL_FIELD_ALBEDO = `
vec3 heroAlbedo(vec3 p, vec3 n, float fresnel) {
  float bragg = 0.5 + 0.5 * sin(quasiWave(p.xy * 1.2, uTime * 0.8) * 8.0 + p.z * 2.0);
  float facets = pow(abs(dot(n, normalize(vec3(0.32, 0.82, 0.46)))), 1.6);
  vec3 crystal = mix(uPaletteA, uPaletteB, bragg);
  crystal = mix(crystal, uPaletteC, facets * 0.28);
  return crystal * (0.66 + 0.25 * bragg + 0.18 * facets) + uPaletteC * pow(fresnel, 0.4) * 1.1;
}
`;

export const PHYSIC_HERO_PRESETS = {
  metaballs: {
    id: "metaballs",
    label: "Gooey Metaballs",
    description: "The original hero language: signed-distance metaballs, smooth unions, pearly Fresnel, and CRT dot bloom.",
    speed: 0.85,
    gooeyness: 1.2,
    cameraDistance: 5.0,
    cameraOrbit: 0,
    viewMode: 0,
    viewScale: 1,
    mouseRadius: 0.55,
    clickRadius: 0.95,
    dotMode: "round",
    scanlines: 0.42,
    bloom: 0.58,
    exposure: 1.35,
    paletteA: [0.95, 0.97, 1.0],
    paletteB: [0.32, 0.58, 1.0],
    paletteC: [0.9, 0.38, 1.0],
    lightDir: [-0.45, 0.78, 0.62],
    sdf: META_SDF,
    albedo: META_ALBEDO,
  },
  lightningField: {
    id: "lightningField",
    label: "Lightning Field",
    description: "Branching capsule SDFs with electric pulse coloring and harder rim light.",
    speed: 1.05,
    gooeyness: 0.72,
    cameraDistance: 4.85,
    cameraOrbit: 0,
    viewMode: 0,
    viewScale: 1,
    mouseRadius: 0.42,
    clickRadius: 0.82,
    dotMode: "slit",
    scanlines: 0.55,
    bloom: 0.82,
    exposure: 1.45,
    paletteA: [0.58, 0.9, 1.0],
    paletteB: [0.95, 0.48, 1.0],
    paletteC: [1.0, 0.95, 0.62],
    lightDir: [-0.45, 0.78, 0.62],
    sdf: LIGHTNING_SDF,
    albedo: LIGHTNING_ALBEDO,
  },
  beadGraph: {
    id: "beadGraph",
    label: "Bead Graph",
    description: "Task-ledger beads and dependencies as graph nodes, capsules, and signal pulses.",
    speed: 0.72,
    gooeyness: 0.82,
    cameraDistance: 4.7,
    cameraOrbit: 0,
    viewMode: 0,
    viewScale: 1,
    mouseRadius: 0.48,
    clickRadius: 0.86,
    dotMode: "round",
    scanlines: 0.38,
    bloom: 0.5,
    exposure: 1.32,
    paletteA: [0.38, 0.88, 0.72],
    paletteB: [0.72, 0.82, 1.0],
    paletteC: [1.0, 0.82, 0.42],
    lightDir: [-0.45, 0.78, 0.62],
    sdf: BEAD_GRAPH_SDF,
    albedo: BEAD_GRAPH_ALBEDO,
  },
  crystalOrbits: {
    id: "crystalOrbits",
    label: "Crystal Orbits",
    description: "Faceted octahedron core with orbit rings and small satellite bodies.",
    speed: 0.6,
    gooeyness: 0.38,
    cameraDistance: 5.15,
    cameraOrbit: 0,
    viewMode: 0,
    viewScale: 1,
    mouseRadius: 0.38,
    clickRadius: 0.74,
    dotMode: "diamond",
    scanlines: 0.32,
    bloom: 0.45,
    exposure: 1.25,
    paletteA: [0.68, 0.95, 0.96],
    paletteB: [0.82, 0.48, 1.0],
    paletteC: [1.0, 0.95, 0.76],
    lightDir: [-0.45, 0.78, 0.62],
    sdf: CRYSTAL_SDF,
    albedo: CRYSTAL_ALBEDO,
  },
  liquidRibbons: {
    id: "liquidRibbons",
    label: "Liquid Ribbons",
    description: "Layered liquid sheets with twisting shear bands, pinch rings, and laminar flow coloring.",
    speed: 0.82,
    gooeyness: 1.0,
    cameraDistance: 4.95,
    cameraOrbit: 0,
    viewMode: 0,
    viewScale: 1,
    mouseRadius: 0.5,
    clickRadius: 0.9,
    dotMode: "square",
    scanlines: 0.34,
    bloom: 0.52,
    exposure: 1.34,
    paletteA: [0.28, 0.92, 0.9],
    paletteB: [0.94, 0.74, 0.42],
    paletteC: [0.55, 0.58, 1.0],
    lightDir: [-0.45, 0.78, 0.62],
    sdf: RIBBON_SDF,
    albedo: RIBBON_ALBEDO,
  },
  eventHorizon: {
    id: "eventHorizon",
    label: "Event Horizon",
    description: "Dark ergosphere, photon ring, warped accretion ribbons, lens bands, and polar jets.",
    speed: 0.58,
    gooeyness: 0.62,
    cameraDistance: 5.25,
    cameraOrbit: 0.35,
    viewMode: 1,
    viewScale: 0.92,
    mouseRadius: 0.34,
    clickRadius: 0.68,
    dotMode: "ring",
    scanlines: 0.28,
    bloom: 0.72,
    exposure: 1.48,
    lightDir: [-0.2, 0.6, 0.9],
    paletteA: [1.0, 0.63, 0.26],
    paletteB: [0.95, 0.22, 0.56],
    paletteC: [0.7, 0.86, 1.0],
    sdf: EVENT_HORIZON_REFINED_SDF,
    albedo: EVENT_HORIZON_REFINED_ALBEDO,
  },
  auroraSheets: {
    id: "auroraSheets",
    label: "Aurora Sheets",
    description: "Ionized curtain sheets with field-aligned ribs, knots, folds, and atmospheric striations.",
    speed: 0.74,
    gooeyness: 0.44,
    cameraDistance: 4.55,
    cameraOrbit: -0.28,
    viewMode: 4,
    viewScale: 1.08,
    mouseRadius: 0.4,
    clickRadius: 0.76,
    dotMode: "slit",
    scanlines: 0.22,
    bloom: 0.64,
    exposure: 1.36,
    lightDir: [-0.55, 0.74, 0.42],
    paletteA: [0.34, 0.95, 0.72],
    paletteB: [0.54, 0.72, 1.0],
    paletteC: [1.0, 0.75, 0.96],
    sdf: AURORA_SHEETS_SDF,
    albedo: AURORA_SHEETS_ALBEDO,
  },
  circuitGlass: {
    id: "circuitGlass",
    label: "Circuit Glass",
    description: "A glass signal substrate with buses, vias, chips, pulse nodes, and etched light paths.",
    speed: 0.48,
    gooeyness: 0.38,
    cameraDistance: 4.7,
    cameraOrbit: 0.15,
    viewMode: 2,
    viewScale: 0.98,
    mouseRadius: 0.36,
    clickRadius: 0.72,
    dotMode: "hex",
    scanlines: 0.3,
    bloom: 0.44,
    exposure: 1.18,
    lightDir: [-0.38, 0.82, 0.5],
    paletteA: [0.7, 0.95, 1.0],
    paletteB: [0.46, 0.62, 0.88],
    paletteC: [0.92, 1.0, 0.76],
    sdf: CIRCUIT_GLASS_SDF,
    albedo: CIRCUIT_GLASS_ALBEDO,
  },
  coralAgents: {
    id: "coralAgents",
    label: "Coral Agents",
    description: "Branching agent-growth structures with soft biological unions.",
    speed: 0.68,
    gooeyness: 0.92,
    cameraDistance: 4.85,
    cameraOrbit: -0.4,
    viewMode: 3,
    viewScale: 0.96,
    mouseRadius: 0.52,
    clickRadius: 0.88,
    dotMode: "round",
    scanlines: 0.34,
    bloom: 0.48,
    exposure: 1.3,
    lightDir: [-0.58, 0.7, 0.5],
    paletteA: [1.0, 0.55, 0.46],
    paletteB: [0.95, 0.84, 0.54],
    paletteC: [0.46, 0.9, 0.8],
    sdf: CORAL_AGENTS_SDF,
    albedo: CORAL_AGENTS_ALBEDO,
  },
  topoStack: {
    id: "topoStack",
    label: "Topographic Stack",
    description: "Height-field iso-bands with fault lines and survey pins for analytical terrain heroes.",
    speed: 0.42,
    gooeyness: 0.36,
    cameraDistance: 5.55,
    cameraOrbit: 0.2,
    viewMode: 2,
    viewScale: 0.86,
    mouseRadius: 0.3,
    clickRadius: 0.62,
    dotMode: "cross",
    scanlines: 0.24,
    bloom: 0.34,
    exposure: 1.18,
    lightDir: [-0.36, 0.88, 0.36],
    paletteA: [0.82, 0.92, 0.82],
    paletteB: [0.44, 0.76, 0.92],
    paletteC: [1.0, 0.76, 0.44],
    sdf: TOPO_STACK_SDF,
    albedo: TOPO_STACK_ALBEDO,
  },
  magneticFilaments: {
    id: "magneticFilaments",
    label: "Magnetic Filaments",
    description: "Dipole field lines, braided flux ropes, current loops, polarity cores, and reconnection sheet.",
    speed: 0.86,
    gooeyness: 0.7,
    cameraDistance: 4.9,
    cameraOrbit: -0.1,
    viewMode: 1,
    viewScale: 1.0,
    mouseRadius: 0.46,
    clickRadius: 0.84,
    dotMode: "diamond",
    scanlines: 0.5,
    bloom: 0.76,
    exposure: 1.42,
    lightDir: [-0.2, 0.62, 0.88],
    paletteA: [0.42, 0.82, 1.0],
    paletteB: [0.98, 0.42, 0.9],
    paletteC: [1.0, 0.95, 0.54],
    sdf: MAGNETIC_FILAMENTS_REFINED_SDF,
    albedo: MAGNETIC_FILAMENTS_REFINED_ALBEDO,
  },
  dataRain: {
    id: "dataRain",
    label: "Data Rain",
    description: "Packet lanes, falling data blocks, parity gates, glyph shards, and diagonal telemetry rails.",
    speed: 1.05,
    gooeyness: 0.45,
    cameraDistance: 4.6,
    cameraOrbit: 0,
    viewMode: 4,
    viewScale: 1.08,
    mouseRadius: 0.38,
    clickRadius: 0.76,
    dotMode: "matrix",
    scanlines: 0.6,
    bloom: 0.58,
    exposure: 1.34,
    lightDir: [-0.2, 0.76, 0.62],
    paletteA: [0.4, 1.0, 0.62],
    paletteB: [0.74, 0.92, 1.0],
    paletteC: [1.0, 0.86, 0.48],
    sdf: DATA_RAIN_REFINED_SDF,
    albedo: DATA_RAIN_REFINED_ALBEDO,
  },
  petalEngine: {
    id: "petalEngine",
    label: "Petal Engine",
    description: "Radial petals around a live core for softer premium hero pages.",
    speed: 0.54,
    gooeyness: 0.5,
    cameraDistance: 4.8,
    cameraOrbit: 0.75,
    viewMode: 1,
    viewScale: 0.92,
    mouseRadius: 0.36,
    clickRadius: 0.7,
    dotMode: "ring",
    scanlines: 0.2,
    bloom: 0.46,
    exposure: 1.28,
    lightDir: [-0.5, 0.68, 0.58],
    paletteA: [1.0, 0.62, 0.74],
    paletteB: [0.96, 0.8, 0.48],
    paletteC: [0.62, 0.82, 1.0],
    sdf: PETAL_ENGINE_SDF,
    albedo: PETAL_ENGINE_ALBEDO,
  },
  vortexLens: {
    id: "vortexLens",
    label: "Vortex Lens",
    description: "Warped lens shells, gated caustic arcs, shear fins, and a compact vortex core.",
    speed: 0.78,
    gooeyness: 0.42,
    cameraDistance: 5.15,
    cameraOrbit: -0.52,
    viewMode: 3,
    viewScale: 0.94,
    mouseRadius: 0.34,
    clickRadius: 0.68,
    dotMode: "hex",
    scanlines: 0.38,
    bloom: 0.62,
    exposure: 1.38,
    lightDir: [-0.45, 0.76, 0.48],
    paletteA: [0.72, 0.9, 1.0],
    paletteB: [0.7, 0.48, 1.0],
    paletteC: [1.0, 0.95, 0.66],
    sdf: VORTEX_LENS_SDF,
    albedo: VORTEX_LENS_ALBEDO,
  },
  prismTowers: {
    id: "prismTowers",
    label: "Prism Towers",
    description: "A faceted glass city with height-field towers, skybridges, crowns, and floor strata.",
    speed: 0.46,
    gooeyness: 0.34,
    cameraDistance: 5.35,
    cameraOrbit: 0.35,
    viewMode: 2,
    viewScale: 0.95,
    mouseRadius: 0.32,
    clickRadius: 0.66,
    dotMode: "square",
    scanlines: 0.26,
    bloom: 0.4,
    exposure: 1.22,
    lightDir: [-0.55, 0.78, 0.3],
    paletteA: [0.78, 0.96, 1.0],
    paletteB: [0.62, 0.66, 0.96],
    paletteC: [1.0, 0.78, 0.46],
    sdf: PRISM_TOWERS_SDF,
    albedo: PRISM_TOWERS_ALBEDO,
  },
  gyroidField: {
    id: "gyroidField",
    marchRelax: 1.3,
    label: "Gyroid Field",
    description: "A triply periodic minimal-surface shell: precise, architectural, and deeply physical.",
    speed: 0.52,
    gooeyness: 0.34,
    cameraDistance: 5.25,
    cameraOrbit: 0.18,
    viewMode: 2,
    viewScale: 0.92,
    mouseRadius: 0.28,
    clickRadius: 0.62,
    dotMode: "hex",
    scanlines: 0.3,
    bloom: 0.42,
    exposure: 1.28,
    lightDir: [-0.38, 0.86, 0.42],
    paletteA: [0.84, 0.96, 0.9],
    paletteB: [0.38, 0.7, 0.92],
    paletteC: [1.0, 0.82, 0.48],
    sdf: GYROID_FIELD_SDF,
    albedo: GYROID_FIELD_ALBEDO,
  },
  lorenzThreads: {
    id: "lorenzThreads",
    label: "Lorenz Threads",
    description: "The real Lorenz attractor: the ODE is integrated on the CPU each frame and the shader skins the live trail with tapered capsules.",
    defines: { LORENZ_TRAIL_POINTS },
    dynamic: createLorenzDynamics,
    speed: 0.82,
    gooeyness: 0.6,
    cameraDistance: 5.05,
    cameraOrbit: -0.25,
    viewMode: 1,
    viewScale: 1.02,
    mouseRadius: 0.42,
    clickRadius: 0.78,
    dotMode: "diamond",
    scanlines: 0.36,
    bloom: 0.58,
    exposure: 1.36,
    lightDir: [-0.2, 0.72, 0.82],
    paletteA: [0.54, 0.92, 1.0],
    paletteB: [1.0, 0.52, 0.82],
    paletteC: [1.0, 0.94, 0.62],
    sdf: LORENZ_THREADS_SDF,
    albedo: LORENZ_THREADS_ALBEDO,
  },
  voronoiCells: {
    id: "voronoiCells",
    marchRelax: 1.3,
    label: "Voronoi Cells",
    description: "True 3D Voronoi: 27-cell F1/F2 nearest-site search, cell walls carved from F2 - F1, and animated nuclei per cell.",
    speed: 0.5,
    gooeyness: 0.48,
    cameraDistance: 5.0,
    cameraOrbit: 0.22,
    viewMode: 0,
    viewScale: 0.98,
    mouseRadius: 0.36,
    clickRadius: 0.72,
    dotMode: "square",
    scanlines: 0.28,
    bloom: 0.44,
    exposure: 1.25,
    lightDir: [-0.45, 0.74, 0.5],
    paletteA: [0.82, 0.96, 1.0],
    paletteB: [0.44, 0.82, 0.62],
    paletteC: [1.0, 0.74, 0.44],
    sdf: VORONOI_CELLS_SDF,
    albedo: VORONOI_CELLS_ALBEDO,
  },
  waveInterference: {
    id: "waveInterference",
    marchRelax: 1.3,
    label: "Wave Interference",
    description: "Three-source interference surfaces for demand waves, risk propagation, and resonance.",
    speed: 0.74,
    gooeyness: 0.44,
    cameraDistance: 5.3,
    cameraOrbit: 0.12,
    viewMode: 3,
    viewScale: 0.94,
    mouseRadius: 0.34,
    clickRadius: 0.7,
    dotMode: "slit",
    scanlines: 0.34,
    bloom: 0.5,
    exposure: 1.34,
    lightDir: [-0.32, 0.8, 0.52],
    paletteA: [0.46, 0.84, 1.0],
    paletteB: [0.72, 0.58, 1.0],
    paletteC: [1.0, 0.88, 0.56],
    sdf: WAVE_INTERFERENCE_SDF,
    albedo: WAVE_INTERFERENCE_ALBEDO,
  },
  kaleidoFold: {
    id: "kaleidoFold",
    marchRelax: 1.3,
    label: "Kaleido Fold",
    description: "Repeated domain folding for impossible symmetrical machinery and premium launch heroes.",
    speed: 0.42,
    gooeyness: 0.38,
    cameraDistance: 5.45,
    cameraOrbit: 0.34,
    viewMode: 2,
    viewScale: 0.86,
    mouseRadius: 0.32,
    clickRadius: 0.64,
    dotMode: "ring",
    scanlines: 0.26,
    bloom: 0.46,
    exposure: 1.3,
    lightDir: [-0.42, 0.84, 0.34],
    paletteA: [0.92, 0.94, 0.88],
    paletteB: [0.62, 0.58, 1.0],
    paletteC: [1.0, 0.76, 0.52],
    sdf: KALEIDO_FOLD_SDF,
    albedo: KALEIDO_FOLD_ALBEDO,
  },
  reactionBands: {
    id: "reactionBands",
    marchRelax: 1.3,
    label: "Reaction Bands",
    description: "A live Gray-Scott reaction-diffusion simulation feeds the surface coloring; analytic bands carry the geometry.",
    simMode: "grayscott",
    speed: 0.62,
    gooeyness: 0.52,
    cameraDistance: 5.2,
    cameraOrbit: -0.12,
    viewMode: 4,
    viewScale: 1.0,
    mouseRadius: 0.38,
    clickRadius: 0.74,
    dotMode: "cross",
    scanlines: 0.3,
    bloom: 0.48,
    exposure: 1.31,
    lightDir: [-0.34, 0.78, 0.58],
    paletteA: [1.0, 0.58, 0.5],
    paletteB: [0.78, 0.92, 0.56],
    paletteC: [0.44, 0.88, 0.84],
    sdf: REACTION_BANDS_SDF,
    albedo: REACTION_BANDS_ALBEDO,
  },
  gravityWell: {
    id: "gravityWell",
    label: "Gravity Well",
    description: "Barycentric masses, orbital trails, and Lagrange markers for physics-heavy control-room heroes.",
    speed: 0.56,
    gooeyness: 0.42,
    cameraDistance: 5.35,
    cameraOrbit: -0.18,
    viewMode: 1,
    viewScale: 0.94,
    mouseRadius: 0.34,
    clickRadius: 0.68,
    dotMode: "ring",
    scanlines: 0.3,
    bloom: 0.52,
    exposure: 1.34,
    lightDir: [-0.42, 0.78, 0.48],
    paletteA: [0.62, 0.88, 1.0],
    paletteB: [1.0, 0.72, 0.48],
    paletteC: [0.94, 0.9, 1.0],
    sdf: GRAVITY_WELL_SDF,
    albedo: GRAVITY_WELL_ALBEDO,
  },
  membraneModes: {
    id: "membraneModes",
    label: "Membrane Modes",
    description: "Mass-spring membrane modes with anchor pins, strain rails, sag, and standing waves.",
    speed: 0.5,
    gooeyness: 0.36,
    cameraDistance: 5.45,
    cameraOrbit: 0.08,
    viewMode: 4,
    viewScale: 0.9,
    mouseRadius: 0.32,
    clickRadius: 0.64,
    dotMode: "hex",
    scanlines: 0.26,
    bloom: 0.42,
    exposure: 1.22,
    lightDir: [-0.5, 0.82, 0.32],
    paletteA: [0.78, 0.94, 1.0],
    paletteB: [0.38, 0.82, 0.72],
    paletteC: [1.0, 0.86, 0.52],
    sdf: MEMBRANE_MODES_SDF,
    albedo: MEMBRANE_MODES_ALBEDO,
  },
  quasicrystalField: {
    id: "quasicrystalField",
    marchRelax: 1.3,
    label: "Quasicrystal Field",
    description: "Fivefold interference, phason drift, Penrose-like bands, and Bragg nodes in one bounded SDF.",
    speed: 0.46,
    gooeyness: 0.4,
    cameraDistance: 5.3,
    cameraOrbit: 0.32,
    viewMode: 2,
    viewScale: 0.88,
    mouseRadius: 0.34,
    clickRadius: 0.66,
    dotMode: "diamond",
    scanlines: 0.32,
    bloom: 0.5,
    exposure: 1.3,
    lightDir: [-0.36, 0.84, 0.4],
    paletteA: [0.9, 0.96, 1.0],
    paletteB: [0.62, 0.54, 1.0],
    paletteC: [1.0, 0.82, 0.46],
    sdf: QUASICRYSTAL_FIELD_SDF,
    albedo: QUASICRYSTAL_FIELD_ALBEDO,
  },
  lissajousKnot: {
    id: "lissajousKnot",
    label: "Lissajous Knot",
    description: "A mathematically clean knot curve made from short SDF capsules and phase-locked motion.",
    speed: 0.7,
    gooeyness: 0.5,
    cameraDistance: 5.1,
    cameraOrbit: 0.44,
    viewMode: 1,
    viewScale: 0.98,
    mouseRadius: 0.36,
    clickRadius: 0.72,
    dotMode: "diamond",
    scanlines: 0.34,
    bloom: 0.54,
    exposure: 1.36,
    lightDir: [-0.46, 0.76, 0.44],
    paletteA: [0.64, 0.9, 1.0],
    paletteB: [1.0, 0.62, 0.74],
    paletteC: [1.0, 0.92, 0.58],
    sdf: LISSAJOUS_KNOT_SDF,
    albedo: LISSAJOUS_KNOT_ALBEDO,
  },
};

export function getPreset(name = "metaballs") {
  return PHYSIC_HERO_PRESETS[name] || PHYSIC_HERO_PRESETS.metaballs;
}

export function listPresets() {
  return Object.values(PHYSIC_HERO_PRESETS).map(({ id, label, description }) => ({
    id,
    label,
    description,
  }));
}
