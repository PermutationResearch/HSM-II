// Shared design data for PhysicHeroMaker.
// Single source of truth for palettes, camera lenses, idea seeds, and
// mutation ranges. The workbench (demo.html), the engines, and the recipe
// layer all import from here — nothing in this file touches the DOM or GPU,
// so it runs in Node for contract tests.

export const PALETTES = {
  pearl: {
    label: "Pearl Signal",
    a: [0.95, 0.97, 1.0],
    b: [0.32, 0.58, 1.0],
    c: [0.9, 0.38, 1.0],
  },
  aurora: {
    label: "Aurora Ledger",
    a: [0.31, 0.92, 0.78],
    b: [0.54, 0.72, 1.0],
    c: [1.0, 0.82, 0.38],
  },
  ember: {
    label: "Warm Approval",
    a: [1.0, 0.68, 0.36],
    b: [0.96, 0.32, 0.42],
    c: [0.7, 0.82, 1.0],
  },
  mineral: {
    label: "Mineral Glass",
    a: [0.76, 0.92, 0.88],
    b: [0.42, 0.62, 0.86],
    c: [0.96, 0.78, 0.48],
  },
  biological: {
    label: "Soft System",
    a: [0.98, 0.5, 0.42],
    b: [0.92, 0.82, 0.54],
    c: [0.42, 0.9, 0.78],
  },
  monochrome: {
    label: "Cold Receipt",
    a: [0.9, 0.92, 0.88],
    b: [0.48, 0.56, 0.62],
    c: [0.8, 0.72, 0.48],
  },
  violetHeat: {
    label: "Violet Heat",
    a: [0.62, 0.82, 1.0],
    b: [0.94, 0.36, 0.86],
    c: [1.0, 0.92, 0.58],
  },
  whiteHot: {
    label: "White Hot",
    a: [1.0, 1.0, 0.92],
    b: [0.75, 0.9, 1.0],
    c: [1.0, 0.88, 0.68],
  },
  oxide: {
    label: "Oxide Lab",
    a: [0.94, 0.78, 0.58],
    b: [0.58, 0.86, 0.82],
    c: [1.0, 0.46, 0.34],
  },
  deepSea: {
    label: "Deep Sea",
    a: [0.42, 0.78, 0.86],
    b: [0.22, 0.34, 0.62],
    c: [0.92, 0.96, 0.72],
  },
  surgical: {
    label: "Surgical Signal",
    a: [0.86, 0.94, 0.9],
    b: [0.28, 0.56, 0.72],
    c: [0.92, 0.62, 0.38],
  },
};

export const VIEWS = {
  frontal: {
    label: "Frontal",
    viewMode: 0,
    viewScale: 1,
    cameraDistance: 5,
    cameraOrbit: 0,
  },
  orbit: {
    label: "Orbit",
    viewMode: 1,
    viewScale: 0.94,
    cameraDistance: 5.05,
    cameraOrbit: 0.28,
  },
  overhead: {
    label: "Overhead",
    viewMode: 2,
    viewScale: 0.9,
    cameraDistance: 5.25,
    cameraOrbit: 0.1,
  },
  oblique: {
    label: "Oblique",
    viewMode: 3,
    viewScale: 0.96,
    cameraDistance: 5.15,
    cameraOrbit: -0.3,
  },
  sidecut: {
    label: "Side Cut",
    viewMode: 4,
    viewScale: 1.08,
    cameraDistance: 4.75,
    cameraOrbit: -0.18,
  },
  macro: {
    label: "Macro",
    viewMode: 1,
    viewScale: 1.34,
    cameraDistance: 4.35,
    cameraOrbit: 0.62,
  },
  longLens: {
    label: "Long Lens",
    viewMode: 0,
    viewScale: 0.78,
    cameraDistance: 5.9,
    cameraOrbit: -0.08,
  },
  diagonal: {
    label: "Diagonal",
    viewMode: 3,
    viewScale: 0.9,
    cameraDistance: 5.45,
    cameraOrbit: 0.52,
  },
  instrument: {
    label: "Instrument",
    viewMode: 4,
    viewScale: 0.88,
    cameraDistance: 5.2,
    cameraOrbit: 0.06,
  },
};

export const DESIGN_IDEAS = [
  { id: "proof-core", label: "Proof Core", copy: "A bright evidence object for trust-heavy Company OS pages.", preset: "metaballs", dot: "round", palette: "pearl", view: "orbit", physics: "Gooey SDF metaballs", structure: "Center-weighted proof object", energy: "calm", textSafety: "Strong lower-left copy safety" },
  { id: "approval-storm", label: "Approval Storm", copy: "High-energy branches for risk, security, or approval gates.", preset: "lightningField", dot: "slit", palette: "violetHeat", view: "sidecut", physics: "Capsule lightning graph", structure: "Diagonal risk burst", energy: "kinetic", textSafety: "Best with dark gradient footer" },
  { id: "ledger-map", label: "Ledger Map", copy: "Task graph beads and dependencies as an operational signal field.", preset: "beadGraph", dot: "round", palette: "aurora", view: "frontal", physics: "Sphere nodes plus capsule edges", structure: "Graph camera hero", energy: "enterprise", textSafety: "Readable for product proof pages" },
  { id: "glass-city", label: "Glass City", copy: "Prismatic infrastructure for a serious enterprise front door.", preset: "prismTowers", dot: "square", palette: "mineral", view: "overhead", physics: "Height-field glass towers", structure: "Dense city grid", energy: "enterprise", textSafety: "Use long lens when copy is large" },
  { id: "market-pulse", label: "Market Pulse", copy: "Magnetic signal lines for data, research, and live intelligence.", preset: "magneticFilaments", dot: "diamond", palette: "violetHeat", view: "orbit", physics: "Dipole field lines plus reconnection", structure: "Braided plasma topology", energy: "kinetic", textSafety: "Good for short headlines" },
  { id: "scenario-horizon", label: "Scenario Horizon", copy: "Forecasting, simulation, and what-if energy with an event horizon.", preset: "eventHorizon", dot: "ring", palette: "ember", view: "orbit", physics: "Ergosphere, photon ring, lens bands", structure: "Circular gravitational focus", energy: "strange", textSafety: "Keep copy below the accretion ring" },
  { id: "gravity-room", label: "Gravity Room", copy: "Barycentric orbits for scenario planning, constraints, and executive decision gravity.", preset: "gravityWell", dot: "ring", palette: "whiteHot", view: "orbit", physics: "N-body orbit trails and Lagrange markers", structure: "Barycentric control field", energy: "strange", textSafety: "Use with short centered copy only" },
  { id: "membrane-board", label: "Membrane Board", copy: "A tensioned work surface for capacity, stress, and operational pressure.", preset: "membraneModes", dot: "hex", palette: "mineral", view: "instrument", physics: "Mass-spring membrane modes", structure: "Pinned strain surface", energy: "enterprise", textSafety: "Excellent for proof and dashboard copy" },
  { id: "quasicrystal-index", label: "Quasicrystal Index", copy: "A crystalline signal field for knowledge maps, references, and pattern discovery.", preset: "quasicrystalField", dot: "diamond", palette: "surgical", view: "overhead", physics: "Fivefold quasicrystal interference", structure: "Penrose-like Bragg lattice", energy: "strange", textSafety: "Keep text in the lower quiet band" },
  { id: "control-board", label: "Control Board", copy: "Glass circuit traces for policy, routing, and system governance.", preset: "circuitGlass", dot: "hex", palette: "monochrome", view: "overhead", physics: "Etched signal substrate", structure: "Readable instrument board", energy: "enterprise", textSafety: "Very safe for dense hero text" },
  { id: "learning-coral", label: "Learning Coral", copy: "Growth and continuous improvement without looking like a generic brain graphic.", preset: "coralAgents", dot: "round", palette: "biological", view: "oblique", physics: "Branching capsule growth", structure: "Vertical learning organism", energy: "calm", textSafety: "Best with left-side copy" },
  { id: "topology", label: "Topology", copy: "Quiet analytical terrain for dashboards, docs, or investor proof pages.", preset: "topoStack", dot: "cross", palette: "mineral", view: "overhead", physics: "Layered sphere contours", structure: "Map-like elevation stack", energy: "calm", textSafety: "Excellent for long product copy" },
  { id: "signal-rain", label: "Signal Rain", copy: "A stricter matrix-like hero for monitoring, logs, and observability.", preset: "dataRain", dot: "matrix", palette: "aurora", view: "sidecut", physics: "Packet lanes, parity gates, telemetry rails", structure: "System-log curtain", energy: "enterprise", textSafety: "Use with tight monospace headlines" },
  { id: "petal-system", label: "Petal System", copy: "A softer premium look for product pages that need warmth.", preset: "petalEngine", dot: "ring", palette: "biological", view: "orbit", physics: "Radial folded petal SDF", structure: "Warm radial core", energy: "calm", textSafety: "Best for short emotional copy" },
  { id: "vortex", label: "Vortex Lens", copy: "Focused motion for launch pages and technical reveals.", preset: "vortexLens", dot: "hex", palette: "whiteHot", view: "oblique", physics: "Nested torus lens", structure: "Central technical reveal", energy: "kinetic", textSafety: "Use wide spacing around title" },
  { id: "aurora-room", label: "Aurora Room", copy: "Smooth atmospheric sheets for voice, memory, and company context.", preset: "auroraSheets", dot: "slit", palette: "aurora", view: "sidecut", physics: "Bounded sinusoidal sheets", structure: "Soft depth curtains", energy: "calm", textSafety: "Safe background for voice/product pages" },
  { id: "liquid-ops", label: "Liquid Ops", copy: "Flowing ribbons for process, agent handoff, and work orchestration.", preset: "liquidRibbons", dot: "square", palette: "ember", view: "macro", physics: "Laminar ribbon sheets", structure: "Macro process flow", energy: "kinetic", textSafety: "Use only short copy in macro view" },
  { id: "crystal-index", label: "Crystal Index", copy: "Faceted orbitals for reference, graph, and structured knowledge pages.", preset: "crystalOrbits", dot: "diamond", palette: "whiteHot", view: "orbit", physics: "Octahedron core with torus orbits", structure: "Indexed knowledge object", energy: "enterprise", textSafety: "Good for docs and reference pages" },
  { id: "minimal-surface", label: "Minimal Surface", copy: "A gyroid shell for serious science, infrastructure, and technical product pages.", preset: "gyroidField", dot: "hex", palette: "surgical", view: "longLens", physics: "Triply periodic minimal surface", structure: "Perforated architectural shell", energy: "enterprise", textSafety: "Excellent with long headlines" },
  { id: "strange-attractor", label: "Strange Attractor", copy: "The real Lorenz system integrated live for agents, learning loops, and emergent coordination.", preset: "lorenzThreads", dot: "diamond", palette: "violetHeat", view: "diagonal", physics: "CPU-integrated Lorenz ODE trail", structure: "Two-lobed orbital thread", energy: "strange", textSafety: "Best with compact copy" },
  { id: "cell-market", label: "Cell Market", copy: "True Voronoi territories for segmentation, markets, and customer cohorts.", preset: "voronoiCells", dot: "square", palette: "oxide", view: "frontal", physics: "F2 - F1 nearest-site cell walls", structure: "Distributed territories", energy: "enterprise", textSafety: "Safe for product explainers" },
  { id: "demand-waves", label: "Demand Waves", copy: "Interference surfaces for forecasting, capacity planning, and external market signals.", preset: "waveInterference", dot: "slit", palette: "deepSea", view: "instrument", physics: "Three-source wave interference", structure: "Resonance sheet", energy: "strange", textSafety: "Use dark footer gradient" },
  { id: "fold-machine", label: "Fold Machine", copy: "Kaleidoscopic domain folding for bold launch pages that still run in one shader.", preset: "kaleidoFold", dot: "ring", palette: "whiteHot", view: "overhead", physics: "Repeated abs-domain folds", structure: "Symmetric machine core", energy: "strange", textSafety: "Keep title outside the center" },
  { id: "reaction-map", label: "Reaction Map", copy: "A live Gray-Scott reaction-diffusion field growing across the surface.", preset: "reactionBands", dot: "cross", palette: "biological", view: "instrument", physics: "Gray-Scott reaction-diffusion coloring", structure: "Organic contour shell", energy: "calm", textSafety: "Good for editorial/product pages" },
  { id: "knot-index", label: "Knot Index", copy: "A Lissajous knot for memory, reference graphs, and continuity over time.", preset: "lissajousKnot", dot: "diamond", palette: "pearl", view: "orbit", physics: "Phase-locked Lissajous capsules", structure: "Continuous mathematical knot", energy: "enterprise", textSafety: "Strong as a technical brand mark" },
];

export const MUTATION_MODES = {
  enterprise: { label: "Enterprise", detail: "Readable, stable, product-safe." },
  calm: { label: "Calm", detail: "Slow, copy-friendly, atmospheric." },
  kinetic: { label: "Kinetic", detail: "Motion-heavy launch energy." },
  strange: { label: "Strange", detail: "Math-forward, surprising forms." },
};

export const POINTER_EFFECTS = {
  glob: { label: "Glob", detail: "Old soft SDF merge." },
  bend: { label: "Bend", detail: "Field bends around cursor." },
  ripple: { label: "Ripple", detail: "Wave-equation water surface." },
  orbit: { label: "Orbit", detail: "Local swirl and torus ring." },
  repel: { label: "Repel", detail: "Carves negative space." },
  spark: { label: "Spark", detail: "Cross-axis energy flare." },
};

export const TYPING_MODES = {
  steady: { label: "Steady", detail: "No text motion." },
  caret: { label: "Caret", detail: "Terminal cursor pulse." },
  reveal: { label: "Reveal", detail: "Step reveal on change." },
  scan: { label: "Scan", detail: "CRT text scan." },
  phase: { label: "Phase", detail: "Soft signal glow." },
};

// Per-mutation-mode randomization ranges used by the seeded Random Hero path.
export const MUTATION_RANGES = {
  paletteJitter: { enterprise: 0.045, calm: 0.06, kinetic: 0.11, strange: 0.11 },
  viewScaleSpread: { enterprise: 0.08, calm: 0.08, kinetic: 0.18, strange: 0.15 },
  viewOrbitSpread: { enterprise: 0.45, calm: 0.16, kinetic: 0.45, strange: 0.45 },
  viewDistanceSpread: 0.38,
  viewScaleClamp: [0.72, 1.42],
  viewDistanceClamp: [4.2, 6.1],
  tuning: {
    enterprise: { warp: 0.18, twist: 0.24, field: [0.85, 1.35] },
    calm: { warp: 0.22, twist: 0.18, field: [0.7, 1.25] },
    kinetic: { warp: 0.48, twist: 0.7, field: [1.05, 2.2] },
    strange: { warp: 0.58, twist: 0.92, field: [1.2, 2.6] },
    fallback: { warp: 0.28, twist: 0.36, field: [0.8, 1.6] },
  },
  speed: {
    enterprise: [0.72, 1.18],
    calm: [0.22, 0.72],
    kinetic: [1.16, 2.15],
    strange: [0.58, 1.72],
    fallback: [0.5, 1.5],
  },
  pointerStrength: {
    enterprise: [0.38, 0.9],
    calm: [0.18, 0.68],
    kinetic: [0.86, 1.65],
    strange: [0.72, 1.9],
    fallback: [0.35, 1.2],
  },
};

// Which shader families each mutation mode may draw from.
export const PRESET_POOLS = {
  strange: /gyroid|lorenz|wave|kaleido|reaction|knot|horizon|vortex/i,
  enterprise: /bead|circuit|topo|prism|crystal|gyroid|voronoi|knot/i,
};

// Cosine palette (Inigo Quilez): color(t) = a + b * cos(2π (c t + d)).
// Samples three stops so the result plugs straight into setPalette({a,b,c}).
export function cosinePalette(coeffs, stops = [0.12, 0.5, 0.86]) {
  const { a, b, c, d } = coeffs;
  const sample = (t) => [0, 1, 2].map((i) =>
    Math.min(1, Math.max(0, a[i] + b[i] * Math.cos(6.2831853 * (c[i] * t + d[i])))));
  return {
    label: coeffs.label || "Cosine / generated",
    a: sample(stops[0]),
    b: sample(stops[1]),
    c: sample(stops[2]),
  };
}

// Draw seeded cosine-palette coefficients; rng is a createSeededRandom instance.
export function randomCosinePalette(rng, mode = "enterprise") {
  const softness = mode === "calm" ? 0.22 : mode === "enterprise" ? 0.3 : 0.45;
  const coeffs = {
    label: "Cosine / generated",
    a: [0.5 + rng.value() * 0.2, 0.5 + rng.value() * 0.2, 0.5 + rng.value() * 0.2],
    b: [softness + rng.value() * 0.25, softness + rng.value() * 0.25, softness + rng.value() * 0.25],
    c: [0.6 + rng.value() * 0.8, 0.6 + rng.value() * 0.8, 0.6 + rng.value() * 0.8],
    d: [rng.value(), rng.value(), rng.value()],
  };
  return cosinePalette(coeffs);
}
