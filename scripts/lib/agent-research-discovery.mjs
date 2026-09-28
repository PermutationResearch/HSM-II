import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, realpathSync, renameSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve, sep } from 'node:path';
import { extractUnits } from './agent-research-symbols.mjs';

const MAX_SOURCE_BYTES = 1_000_000;
const MAX_JUDGE_CANDIDATES = 160;
const MAX_GUIDED_CANDIDATES = 14;
const MAX_GUIDED_DECLARATIONS = 28;
const CODE_GLOB = '*.{rs,ts,tsx,mts,cts,js,jsx,mjs,cjs,py,sh,sql,go,java,kt,swift,c,cc,cpp,h,hpp,toml,yaml,yml}';
const STOP = new Set(['about', 'after', 'does', 'from', 'have', 'into', 'that', 'the', 'their',
  'there', 'these', 'this', 'what', 'when', 'where', 'which', 'with', 'would', 'your', 'how',
  'and', 'are', 'for', 'was', 'were', 'why']);

export function queryTerms(query) {
  return [...new Set((query.toLowerCase().match(/[\p{L}\p{N}_]{3,}/gu) ?? [])
    .filter((term) => !STOP.has(term))
    .map((term) => term.length > 5
      ? term.replace(/(?:ations|ation|ments|ment|ingly|edly|ions|ion|ing|ed|als|al|es|s)$/, '')
      : term)
    .filter((term) => term.length >= 3))].slice(0, 10);
}

export function sensitivePath(path) {
  return /(?:^|\/)(?:\.env(?:\.[^/]*)?|id_rsa|id_ed25519|secrets?|\.ssh)(?:\/|$)/i.test(path)
    || /\.(?:pem|key|p12|pfx)$/i.test(path);
}

function hash(value) {
  return createHash('sha256').update(value).digest('hex');
}

function inventory(root, scope, include = []) {
  const args = ['--files', '--null', '--no-require-git',
    ...(scope === 'code' ? ['--type-add', `hsmcode:${CODE_GLOB}`, '--type', 'hsmcode'] : []),
    ...include.flatMap((pattern) => ['--glob', pattern]),
    '--glob', '!claudedocs/**', '--glob', '!**/.zvec-grep/**',
    '--glob', '!**/node_modules/**', '--glob', '!**/target/**', '--glob', '!**/dist/**',
    '--glob', '!**/.env*', '--glob', '!**/secrets/**', '--glob', '!**/.ssh/**',
    '--glob', '!**/*.{pem,key,p12,pfx}'];
  const tree = { path: '', name: '.', dirs: new Map(), files: [] };
  let stdout;
  try {
    stdout = execFileSync('rg', args, { cwd: root, encoding: 'utf8', timeout: 30_000,
      maxBuffer: 16 * 1024 * 1024, stdio: ['ignore', 'pipe', 'pipe'] });
  } catch (error) {
    if (error.status === 1) return tree;
    throw error;
  }
  for (const path of stdout.split('\0')) {
    if (!path || path.startsWith('/') || path.split('/').includes('..') || sensitivePath(path)) continue;
    const parts = path.split('/');
    let node = tree;
    for (const part of parts.slice(0, -1)) {
      if (!node.dirs.has(part)) node.dirs.set(part, {
        path: node.path ? `${node.path}/${part}` : part, name: part, dirs: new Map(), files: [],
      });
      node = node.dirs.get(part);
    }
    node.files.push(path);
  }
  return tree;
}

function treeContainsFile(tree, path) {
  const parts = path.split('/');
  let node = tree;
  for (const part of parts.slice(0, -1)) {
    node = node.dirs.get(part);
    if (!node) return false;
  }
  return node.files.includes(path);
}

function loadCache(root, cacheDir) {
  const directory = cacheDir ? resolve(cacheDir) : join(tmpdir(), 'hsm-agent-research');
  const path = join(directory, `${hash(root).slice(0, 16)}.json`);
  try {
    const value = JSON.parse(readFileSync(path, 'utf8'));
    return { path, rows: value && typeof value === 'object' ? value : {} };
  } catch {
    return { path, rows: {} };
  }
}

function saveCache(cache) {
  mkdirSync(dirname(cache.path), { recursive: true, mode: 0o700 });
  const entries = Object.entries(cache.rows).slice(-20_000);
  const temp = `${cache.path}.${process.pid}.tmp`;
  writeFileSync(temp, JSON.stringify(Object.fromEntries(entries)), { mode: 0o600 });
  renameSync(temp, cache.path);
}

function heuristic(query, candidate, stage) {
  const terms = queryTerms(query);
  if (!terms.length) return 0;
  const path = candidate.path.toLowerCase();
  const preview = candidate.preview.toLowerCase();
  const pathCount = terms.filter((term) => path.includes(term)).length;
  const previewCount = terms.filter((term) => preview.includes(term)).length;
  const sourcePrior = /^(src|crates|services|web|scripts|config)(\/|$)/.test(path) ? 0.08 : 0;
  const rootPrior = stage === 'directory' && /^(src|crates|services|web)(\/|$)/.test(path) ? 0.12 : 0;
  if (stage === 'declaration') {
    const name = candidate.unit?.name?.toLowerCase() ?? '';
    const nameCount = terms.filter((term) => name.includes(term)).length;
    return Math.min(1, (nameCount / terms.length) * 0.6
      + (previewCount / terms.length) * 0.25 + (pathCount / terms.length) * 0.1
      + sourcePrior * 0.5);
  }
  return Math.min(1, (pathCount / terms.length) * 0.55
    + (previewCount / terms.length) * 0.35 + sourcePrior + rootPrior);
}

function nameRelevance(query, path) {
  const terms = queryTerms(query);
  const lower = path.toLowerCase();
  return terms.filter((term) => lower.includes(term)).length;
}

function judgeBatch(context, stage, candidates) {
  if (!candidates.length) return [];
  const scored = new Map();
  const missing = [];
  for (const candidate of candidates) {
    const key = hash(JSON.stringify([context.providerId, context.query, stage, candidate.path,
      candidate.preview, candidate.sourceHash ?? null]));
    const cached = context.cache.rows[key];
    if (typeof cached === 'number') scored.set(candidate.id, cached);
    else missing.push({ ...candidate, key });
  }
  if (missing.length) {
    if (context.judgeBin && (stage === 'declaration'
      || (context.modelGuided && ['directory', 'file-preview'].includes(stage)))) {
      const input = JSON.stringify({ schema: 'hsm.agent_research_judge.v1', question: context.query,
        stage, candidates: missing.map(({ id, path, kind, preview }) => ({ id, path, kind, preview })) });
      const scriptAdapter = context.judgeBin.endsWith('.mjs');
      const stdout = execFileSync(scriptAdapter ? process.execPath : context.judgeBin,
        scriptAdapter ? [context.judgeBin] : [], { input, encoding: 'utf8', timeout: 45_000,
        maxBuffer: 1_000_000, stdio: ['pipe', 'pipe', 'pipe'] });
      const response = JSON.parse(stdout);
      const rows = new Map((response.scores ?? []).map((row) => [row.id, row.score]));
      for (const candidate of missing) {
        const score = rows.get(candidate.id);
        if (typeof score !== 'number' || !Number.isFinite(score) || score < 0 || score > 1) {
          throw new Error(`judge returned no valid 0..1 score for ${candidate.id}`);
        }
        scored.set(candidate.id, score);
        context.cache.rows[candidate.key] = score;
      }
      context.modelJudgments[stage] = (context.modelJudgments[stage] ?? 0) + missing.length;
    } else {
      for (const candidate of missing) {
        const score = heuristic(context.query, candidate, stage);
        scored.set(candidate.id, score);
        context.cache.rows[candidate.key] = score;
      }
    }
    context.judgments += missing.length;
  }
  return candidates.map((candidate) => ({ ...candidate, score: scored.get(candidate.id) }))
    .sort((a, b) => b.score - a.score || a.path.localeCompare(b.path));
}

function previewFile(root, path, terms) {
  if (sensitivePath(path)) return null;
  const absolute = resolve(root, path);
  try {
    const canonical = realpathSync(absolute);
    if (!canonical.startsWith(`${root}${sep}`)) return null;
    const stat = statSync(canonical);
    if (!stat.isFile() || stat.size > MAX_SOURCE_BYTES) return null;
    const content = readFileSync(canonical, 'utf8');
    if (content.includes('\0')) return null;
    const lines = content.split(/\r?\n/);
    const first = lines.slice(0, 16).join('\n');
    const matches = [];
    for (let index = 16; index < lines.length && matches.length < 8; index += 1) {
      const lower = lines[index].toLowerCase();
      if (terms.some((term) => lower.includes(term))) matches.push(`${index + 1}: ${lines[index]}`);
    }
    return { content, sourceHash: hash(content),
      preview: `${first}\n${matches.join('\n')}`.slice(0, 3_000) };
  } catch {
    return null;
  }
}

function seedScore(path, seeds) {
  let best = 0;
  for (const seed of seeds) {
    if (seed.path !== path && !seed.path.startsWith(`${path}/`)) continue;
    const score = Number.isFinite(seed.score) ? Math.max(0, Math.min(1, seed.score)) : 0.5;
    best = Math.max(best, 0.4 + score * 0.55);
  }
  return best;
}

function selectUnits(candidates, terms, limit, skipWeak) {
  const ranked = candidates.map((candidate) => {
    const testPenalty = !terms.includes('test')
      && /(?:^|\/)(?:tests?\/|[^/]+\.test\.[^/]+$|[^/]+_tests?\.[^/]+$)/.test(candidate.path)
      ? 0.15 : 0;
    return { ...candidate, finalScore: Math.max(0, Math.min(1,
      candidate.score * 0.7 + candidate.fileScore * 0.2
      + (candidate.seed ? 0.1 : 0) - testPenalty)) };
  }).sort((a, b) => b.finalScore - a.finalScore
    || a.path.localeCompare(b.path) || a.unit.start - b.unit.start);
  const selected = [];
  const perFile = new Map();
  for (const candidate of ranked) {
    if (skipWeak && candidate.finalScore <= 0.08) continue;
    if ((perFile.get(candidate.path) ?? 0) >= 3) continue;
    selected.push(candidate);
    perFile.set(candidate.path, (perFile.get(candidate.path) ?? 0) + 1);
    if (selected.length >= limit) break;
  }
  return selected;
}

export function discover(options, seeds = []) {
  const tree = inventory(options.root, options.scope, options.include);
  seeds = seeds.filter((seed) => treeContainsFile(tree, seed.path));
  const cache = loadCache(options.root, options.cacheDir);
  const providerId = options.judgeBin
    ? `judge:${hash(readFileSync(options.judgeBin))}:${process.env.AGENT_RESEARCH_JUDGE_ID ?? ''}:${process.env.OPENJEV_URL ?? ''}`
    : 'lexical-v5';
  const context = { query: options.query, judgeBin: options.judgeBin,
    modelGuided: options.judgeMode === 'research', providerId, cache,
    judgments: 0, modelJudgments: {} };
  const terms = queryTerms(options.query);
  const queue = [{ node: tree, score: 1, depth: 0 }];
  const selected = new Map();
  let expanded = 0;
  let prunedDirectories = 0;
  let previewedFiles = 0;

  while (queue.length && expanded < options.maxDirs) {
    queue.sort((a, b) => b.score - a.score || a.node.path.localeCompare(b.node.path));
    const { node, depth, score: directoryScore } = queue.shift();
    expanded += 1;
    if (depth < options.maxDepth) {
      const dirs = [...node.dirs.values()].map((child) => ({ id: child.path, path: child.path,
        kind: 'directory', preview: [...child.dirs.keys(), ...child.files.map((path) => path.split('/').at(-1))]
          .sort((a, b) => nameRelevance(options.query, b) - nameRelevance(options.query, a)
            || a.localeCompare(b)).slice(0, 80).join(' ') }));
      const rankedDirs = judgeBatch(context, 'directory', dirs
        .sort((a, b) => Math.max(heuristic(options.query, b, 'directory'), seedScore(b.path, seeds))
          - Math.max(heuristic(options.query, a, 'directory'), seedScore(a.path, seeds)))
        .slice(0, context.modelGuided ? MAX_GUIDED_CANDIDATES : MAX_JUDGE_CANDIDATES))
        .map((candidate) => ({ ...candidate, score: Math.max(candidate.score,
          seedScore(candidate.path, seeds)) }));
      prunedDirectories += Math.max(0, dirs.length - Math.min(rankedDirs.length, options.beam));
      for (const candidate of rankedDirs.sort((a, b) => b.score - a.score).slice(0, options.beam)) {
        queue.push({ node: node.dirs.get(candidate.path.split('/').at(-1)),
          score: candidate.score + depth * 0.001, depth: depth + 1 });
      }
    }
    const names = node.files.map((path) => ({ id: path, path, kind: 'file',
      preview: path.split('/').at(-1) }))
      .sort((a, b) => Math.max(heuristic(options.query, b, 'file-name'), seedScore(b.path, seeds))
        - Math.max(heuristic(options.query, a, 'file-name'), seedScore(a.path, seeds)))
      .slice(0, MAX_JUDGE_CANDIDATES);
    const rankedNames = judgeBatch(context, 'file-name', names)
      .map((candidate) => ({ ...candidate, score: Math.max(candidate.score,
        seedScore(candidate.path, seeds)) }));
    for (const candidate of rankedNames.sort((a, b) => b.score - a.score)
      .slice(0, options.filesPerDir)) {
      const file = previewFile(options.root, candidate.path, terms);
      if (!file) continue;
      previewedFiles += 1;
      selected.set(candidate.path, { ...file, directoryScore });
    }
  }

  for (const seed of seeds) {
    if (!selected.has(seed.path)) {
      const file = previewFile(options.root, seed.path, terms);
      if (file) { selected.set(seed.path, { ...file, directoryScore: 0 }); previewedFiles += 1; }
    }
  }
  const previews = [...selected].map(([path, file]) => ({ id: path, path, kind: 'file',
    preview: file.preview, sourceHash: file.sourceHash, directoryScore: file.directoryScore }));
  const fileCandidates = context.modelGuided
    ? previews.sort((a, b) => (b.directoryScore + seedScore(b.path, seeds))
      - (a.directoryScore + seedScore(a.path, seeds)) || a.path.localeCompare(b.path))
      .slice(0, MAX_GUIDED_CANDIDATES)
    : previews;
  const rankedFiles = judgeBatch(context, 'file-preview', fileCandidates)
    .map((candidate) => ({ ...candidate, score: Math.max(candidate.score,
      seedScore(candidate.path, seeds)) }))
    .sort((a, b) => b.score - a.score || a.path.localeCompare(b.path))
    .slice(0, Math.max(options.limit * 8, 48));

  const shortlisted = [];
  for (const file of rankedFiles) {
    const declarations = extractUnits(file.path, selected.get(file.path).content);
    const candidates = declarations.map((unit, index) => ({
      id: `${file.path}:${index}`, path: file.path, kind: 'declaration',
      preview: `${unit.name}\n${unit.preview}`, sourceHash: selected.get(file.path).sourceHash, unit,
    }));
    const preliminary = candidates.sort((a, b) => {
      const relevance = (candidate) => {
        const seeded = seeds.some((hit) => hit.path === file.path
          && hit.line_start >= candidate.unit.start && hit.line_start <= candidate.unit.end);
        return Math.max(heuristic(options.query, candidate, 'declaration'), seeded ? 1 : 0);
      };
      return relevance(b) - relevance(a);
    }).slice(0, 40);
    for (const candidate of preliminary) {
      const seed = seeds.find((hit) => hit.path === file.path
        && hit.line_start >= candidate.unit.start && hit.line_start <= candidate.unit.end);
      shortlisted.push({ ...candidate, fileScore: file.score, seed });
    }
  }
  shortlisted.sort((a, b) => (heuristic(options.query, b, 'declaration') + b.fileScore * 0.2
    + (b.seed ? 0.1 : 0)) - (heuristic(options.query, a, 'declaration') + a.fileScore * 0.2
    + (a.seed ? 0.1 : 0)));
  const pool = shortlisted.slice(0, 240);
  const lexicalScores = options.judgeBin
    ? pool.map((candidate) => ({ ...candidate,
      score: heuristic(options.query, candidate, 'declaration') }))
    : judgeBatch(context, 'declaration', pool);
  const lexicalLeads = selectUnits(lexicalScores, terms, options.limit, true);
  // Rerank mode sees only the lexical leads. Guided mode judges a wider
  // declaration shortlist after model-guided directory and file decisions.
  // The caller reserves lexical leads separately to protect against bad choices.
  const guidedPool = [];
  const guidedPerFile = new Map();
  for (const candidate of pool) {
    if ((guidedPerFile.get(candidate.path) ?? 0) >= 6) continue;
    guidedPool.push(candidate);
    guidedPerFile.set(candidate.path, (guidedPerFile.get(candidate.path) ?? 0) + 1);
    if (guidedPool.length >= MAX_GUIDED_DECLARATIONS) break;
  }
  const reranked = options.judgeBin
    ? selectUnits(judgeBatch(context, 'declaration', context.modelGuided
      ? guidedPool : lexicalLeads), terms, options.limit, false)
    : lexicalLeads;
  const selectedUnits = reranked.map((candidate) => ({
    path: candidate.path, name: candidate.unit.name, start: candidate.unit.start,
    end: candidate.unit.end, excerptLine: candidate.seed?.line_start ?? candidate.unit.start,
    score: candidate.finalScore,
  }));
  saveCache(cache);
  return {
    units: selectedUnits,
    stats: { expanded_directories: expanded, pruned_directories: prunedDirectories,
      previewed_files: previewedFiles, judgments: context.judgments,
      model_judgments: context.modelJudgments,
      cache_entries: Object.keys(cache.rows).length, eligible_seeds: seeds.length },
    judge: options.judgeBin
      ? (options.judgeBin.endsWith('agent-research-openjev-judge.mjs')
        ? (context.modelGuided ? 'openjev_guided' : 'openjev_choice')
        : (context.modelGuided ? 'command_guided' : 'command'))
      : 'lexical_heuristic',
  };
}
