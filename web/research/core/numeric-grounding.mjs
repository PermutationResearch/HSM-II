// Check answer claims and visual figures against this turn's evidence.

// --- spelled-out quantities ---

const UNITS = String.raw`(?:percent|per\s*cent|percentage\s+points?|pct|pp|bps|basis\s+points?|points?|times|fold|x|dollars?|usd[ct]?|cents?|btc|eth|sol|bitcoins?|ethers?|k|grand|bucks?|contracts?|shares?)`;
const SMALL = 'zero|one|two|three|four|five|six|seven|eight|nine|ten';
const TEENS = 'eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen';
const TENS = 'twenty|thirty|forty|fourty|fifty|sixty|seventy|eighty|ninety';
const NUMBER_WORD = `(?:${SMALL}|${TEENS}|${TENS}|hundred|thousand|million|billion|trillion|dozen)`;
const SPELLED = [
  // "forty percent", "two hundred dollars", "twenty-five bps", "twelve points"
  new RegExp(String.raw`\b${NUMBER_WORD}(?:[\s-]+(?:and\s+)?${NUMBER_WORD})*[\s-]+${UNITS}(?![\w-])`, 'i'),
  // any number word of eleven or more stands for a figure on its own: "closed at ninety-seven"
  new RegExp(String.raw`\b(?:${TEENS}|${TENS})(?:[\s-]+(?:${SMALL}))?\b`, 'i'),
  // "a million", "several thousand", "thousands of", "dozens", "scores of"
  new RegExp(String.raw`\b(?:a|an|several|few|tens\s+of|hundreds\s+of|${NUMBER_WORD})\s+(?:hundred|thousand|million|billion|trillion)s?\b`, 'i'),
  /\b(?:hundreds|thousands|millions|billions|trillions|dozens)\b|\bscores\s+of\b/i,
  // "one in three", "two out of five", "one of every four"
  new RegExp(String.raw`\b${NUMBER_WORD}\s+(?:in|out\s+of|of\s+every)\s+(?:${NUMBER_WORD}|every)\b`, 'i'),
  // "one point five"
  new RegExp(String.raw`\b(?:${SMALL})\s+point\s+(?:${SMALL})\b`, 'i'),
  // "half of", "a third of", "two thirds of", "one-third", "an eighth of", "three quarters of"
  /\bhalf\s+(?:of|the)\b/i,
  new RegExp(String.raw`\b(?:a|an|one|two|three|four|${NUMBER_WORD})\s+(?:halves|thirds?|quarters?|fifths?|eighths?|tenths?)\s+of\b`, 'i'),
  /\b(?:one|two|three|four|five|seven|nine)-(?:half|halves|thirds?|quarters?|fifths?|eighths?|tenths?)\b/i,
  // "doubled", "trebled", "tenfold", "twice", "double-digit", "six figures"
  /\b(?:doubled|tripled|trebled|quadrupled|halved|twice|thrice|(?:two|three|four|five|ten|hundred)fold)\b/i,
  /\b(?:single|double|triple)-digit\b|\b(?:five|six|seven|eight|nine)[\s-]figures?\b|\ba\s+couple\s+of\s+(?:percent|points|bps)\b/i,
  // approximate quantities: "fortyish", "mid-teens", "a basis point", "half a percent", "almost double"
  /\b(?:twenty|thirty|forty|fourty|fifty|sixty|seventy|eighty|ninety)ish\b|\b(?:low|mid|high)-(?:single\s+digits|teens|twenties|thirties|forties|fifties|sixties|seventies|eighties|nineties)\b/i,
  /\ba\s+(?:basis\s+point|bp)\b|\bhalf\s+(?:a|of\s+a)\s+(?:percent|point|basis\s+point|bp)\b|\b(?:a|one)\s+point\s+and\s+a\s+half\b|\b(?:one|two|three)\s+dot\s+(?:zero|one|two|three|four|five|six|seven|eight|nine)\b/i,
  /\b(?:almost|nearly|roughly|about|over|more\s+than)\s+(?:double|triple|half)\b|\b(?:doubling|tripling|quadrupling|halving)\b|\b(?:a|couple|few)\s+dozen\b|\bthree\s+quarters\b/i,
  // French and Spanish tens, "pour cent", "por ciento", halves
  /\b(?:vingt|trente|quarante|cinquante|soixante|quatre-vingts?|milliards?|veinte|treinta|cuarenta|cincuenta|sesenta|setenta|ochenta|noventa|millones)\b/i,
  /\bpour\s+cent\b|\bpor\s+ciento\b|\bla\s+moiti[ée](?!\p{L})|\bla\s+mitad\b/iu,
  // Chinese numerals with a magnitude, percent or decimal point: 四十二, 百分之十, 三点五
  /[〇零一二三四五六七八九十两]+[十百千万億亿兆]|百分之|[〇零一二三四五六七八九十两]+点[〇零一二三四五六七八九]/u,
];

/** Does `text` spell out a quantity in words? */
export function spelledQuantity(text) {
  if (typeof text !== 'string' || !text) return false;
  const folded = text.normalize('NFKC');
  return SPELLED.some(pattern => pattern.test(folded));
}

// --- dates, times and names that are not figures ---

const MONTH = String.raw`(?:Jan(?:uary)?|Feb(?:ruary)?|Mar(?:ch)?|Apr(?:il)?|May|June?|July?|Aug(?:ust)?|Sep(?:t(?:ember)?)?|Oct(?:ober)?|Nov(?:ember)?|Dec(?:ember)?)`;
const DAY = String.raw`(?:0?[1-9]|[12]\d|3[01])`;
const YEAR = String.raw`(?:19|20)\d{2}`;
const NOT_A_FIGURE = [
  /\b\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)?\b/g, // ISO dates and timestamps
  /\b(?:[01]?\d|2[0-3]):[0-5]\d(?::[0-5]\d(?:\.\d+)?)?(?:Z|\s*[AP]M)?\b/gi, // clock times
  new RegExp(String.raw`\b(?:0?[1-9]|1[0-2])(?:\/${DAY}\/(?:\d{4}|\d{2})|-${DAY}(?![.,]\d|\s*%))\b`, 'g'), // 11/07/2026, 11-27
  new RegExp(String.raw`\b${DAY}\/(?:0?[1-9]|1[0-2])\/(?:\d{4}|\d{2})\b`, 'g'), // 07/11/2026
  new RegExp(String.raw`\b${MONTH}\.?\s+${DAY}\b(?![.,]\d|\s*%)(?:,?\s+${YEAR})?`, 'gi'), // Nov 7, 2026
  new RegExp(String.raw`\b${DAY}\s+${MONTH}\b\.?(?:\s+${YEAR})?`, 'gi'), // 7 Nov 2026
  new RegExp(String.raw`\b${MONTH}\.?\s+${YEAR}\b`, 'gi'), // Nov 2026
  new RegExp(String.raw`\b(?:FY\s?|Q[1-4]\s+|year\s+|in\s+|since\s+|during\s+|until\s+|before\s+|by\s+|after\s+|for\s+|of\s+|the\s+)${YEAR}\b(?![.,]\d|\s*%)`, 'gi'), // a year in context
  /\bQ[1-4]\b/gi,
  /\b24(?:-hour|h)\b/gi,
  /(?:√|\bsqrt|\bsquare root of)\s*\(?\s*(?:365|360|252|52|12)\s*\)?/gi, // an annualization constant
];
// Names whose digits are part of the name, not a figure.
const NAMES = /\b(?:S&P\s?500|[Vv]\d{1,2}(?:\.\d+)?|[A-Za-z][\w.]*(?:-[\w.]+)*-\d{1,2}[A-Z]{3}\d{2,4}\b(?:-[\w.]+)*|ERC-?\d+|GPT-\d+(?:\.\d+)?|10-[KQ]|8-K|Layer\s?[123]|Web[23]|L[123]|H100|A100|x402|1INCH|HIP-4|Black-76|(?:10|25)-?d(?:elta)?|BTC_USDC_PERP)\b|\b0x[0-9a-z]+(?:(?:…|\.{2,3})[0-9a-f]+)?\b|\b[1-9A-HJ-NP-Za-km-z]{32,44}\b|\b[a-z_]+\d\w*/gi;
// Candle intervals, lowercase and never after a currency: "$5M" is five million.
const INTERVALS = /(?<![$€£¥\d.])\b(?:m15|1m|5m|15m|1h|4h|1d|1w)\b/g;
const LIST_MARKER = /^\s*(?:\*\*)?\d+[.)](?:\s|$)/gm;
const URL = /\bhttps?:\/\/\S+/gi;

const stripReferences = text => text.replace(/\{\{value:[a-z]+\}\}/g, ' ');
// A code-formatted identifier (`KXFEDDECISION-26DEC-H25`) is a name; `76%` in code formatting is still a figure.
const CODE_IDENTIFIER = /`(?:[A-Za-z][A-Za-z0-9_.:\/-]*|(?=[^`]*[A-Za-z])[A-Za-z0-9_.:\/-]{12,})`/g;
// The person's own numbers: compare by value (comma/space thousands, comma decimals), require a measuring
// unit match, and allow a currency to be kept, dropped or "$" on a bare number; NFKC first.
const NUM = String.raw`([$€£¥])?(\d{1,3}(?:[, ]\d{3})+(?:\.\d+)?|\d+(?:[.,]\d+)?)`;
const UNIT_AFTER = String.raw`(?:\s?(%|percent|pct|bps?|pp|x|k|m|bn|b|usd|dollars?|cents?|¢)(?![a-z]))?`;
const unitOf = u => String(u || '').toLowerCase().replace(/s$/, '');
const valueOf = t => /^\d{1,3}([, ]\d{3})+(\.\d+)?$/.test(t) ? Number(t.replace(/[, ]/g, '')) : Number(t.replace(',', '.'));
/** Numbers the person typed, each with its value, measuring unit and currency, for restating in an answer. */
export function numbersInQuestion(question) {
  const out = [];
  for (const m of String(question || '').normalize('NFKC').matchAll(new RegExp(NUM + UNIT_AFTER, 'gi'))) out.push({ cur: m[1] || '', num: m[2], value: valueOf(m[2]), unit: unitOf(m[3]) });
  return out;
}
const stripAllowed = (text, allow) => {
  if (!allow?.length) return text;
  return text.replace(new RegExp(NUM + UNIT_AFTER, 'gi'), (whole, cur = '', num, unit) =>
    allow.some(a => a.value === valueOf(num) && a.unit === unitOf(unit) && (!cur || cur === a.cur || cur === '$' && !a.cur)) ? ' ' : whole);
};
const stripNonFigures = (text, allow) => {
  let rest = stripAllowed(stripReferences(text).normalize('NFKC').replace(URL, ' ').replace(CODE_IDENTIFIER, ' '), allow).replace(LIST_MARKER, ' ').replace(NAMES, ' ').replace(INTERVALS, ' ');
  for (const pattern of NOT_A_FIGURE) rest = rest.replace(pattern, ' ');
  return rest;
};

/** Does `text` state a number that did not come from a {{value:x}} reference? */
export function hasNumericClaim(text, { allow } = {}) {
  if (typeof text !== 'string') return false;
  // Fractions, superscripts, circled and roman numerals before normalising.
  if (/[\p{No}\p{Nl}]/u.test(stripReferences(text))) return true;
  const rest = stripNonFigures(text, allow);
  if (/\p{Nd}/u.test(rest)) return true;
  return spelledQuantity(rest);
}

/** The figures that made `hasNumericClaim` true, quoted with a little context, for the rewrite request. */
export function unsupportedFigures(text, { allow } = {}) {
  if (typeof text !== 'string') return [];
  const rest = stripNonFigures(text, allow), found = [];
  for (const m of rest.matchAll(/[$€£]?\s?\p{Nd}[\p{Nd}.,:]*(?:\s?(?:%|¢|bps?\b|pp\b|bn\b|[kmbx]\b|usd\b|cents?\b))?/giu)) { const f = m[0].trim(); if (f && !found.includes(f)) found.push(f); if (found.length >= 8) break; }
  return found;
}

// --- numerals in visual text ---

/**
 * The numerals a reader would take as figures in `text`, each with the value
 * as written, its decimals, the scale its suffix implies, whether it is a
 * percent, and whether it carries an explicit minus sign. Dates, times and
 * identifiers (letters or #/_ touching the digits) are not figures.
 */
export function numeralsIn(text) {
  if (typeof text !== 'string' || !text) return [];
  let rest = stripNonFigures(text);
  const found = [];
  rest = rest.replace(/(?<![\w.])([-−]?)(\d+(?:\.\d+)?)[eE]([-+]?\d+)(?![\w.])/g, (match, sign, mantissa, exponent) => {
    const value = Number(`${sign ? '-' : ''}${mantissa}e${exponent}`);
    if (Number.isFinite(value)) found.push({ text: match, value, decimals: Math.max(0, decimalsOf(mantissa) - Number(exponent)), scale: 1, percent: false, signed: Boolean(sign), unit: false });
    return ' ';
  });
  // The optional space belongs to a unit suffix only: "25,000 USDC" is a
  // figure followed by a word, while "15m" or "v2" touch letters directly.
  const numeral = /([#_\p{L}]?)([-+−]?\$?)(\d{1,3}(?:,\d{3})+|\d+)(\.\d+)?(\s?(?:%|bps|[kKMB](?![\p{L}])|x(?![\p{L}])))?([\p{L}_]?)/gu;
  for (const match of rest.matchAll(numeral)) {
    const [, before, sign, whole, fraction = '', spacedSuffix = '', after] = match;
    const suffix = spacedSuffix.trim();
    if (before || (after && !suffix)) continue; // part of an identifier: v1, #106090, BTC_2
    const negative = /[-−]/.test(sign);
    const value = Number(`${negative ? '-' : ''}${whole.replace(/,/g, '')}${fraction}`);
    if (!Number.isFinite(value)) continue;
    const decimals = fraction ? fraction.length - 1 : 0;
    const scale = { k: 1e3, K: 1e3, M: 1e6, B: 1e9 }[suffix] ?? 1;
    found.push({ text: match[0].trim(), value, decimals, scale, percent: suffix === '%', signed: negative, unit: suffix !== '' && suffix !== '%' });
  }
  return found;
}

// --- measured values ---

const MAX_MEASURED = 200_000;
const DECIMAL_STRING = /^[-+]?\d+(?:\.\d+)?(?:[eE][-+]?\d+)?$/;

/** The measure a field path or a phrase names (price, change, return, spread, profit...), or null. */
export function measureKind(text) {
  const value=String(text??'').replaceAll('_',' ');
  if (/\bmarket\s*(?:capitalization|cap)\b/i.test(value)) return 'market_cap';
  if (/\b(?:profits?|pnl|earnings)\b/i.test(value)) return 'profit';
  if (/\b(?:revenue|sales)\b/i.test(value)) return 'revenue';
  if (/\bdividends?\b/i.test(value)) return 'dividend';
  if (/\b(?:loss(?:es)?|lost|drawdown)\b/i.test(value)) return 'loss';
  if (/\b(?:returns?|returned|ret)\b/i.test(value)) return 'return';
  if (/\b(?:chang(?:e|ed)|declin(?:e|ed)|gain(?:ed|s)?|fell|fall|rose|ris(?:e|en)|decreas(?:e|ed)|increas(?:e|ed)|drop(?:ped)?|plung(?:e|ed)|plummet(?:ed)?|surg(?:e|ed)|ralli(?:ed|es)|jump(?:ed)?|slid|slip(?:ped)?|shed|sank|slump(?:ed)?|tumbl(?:e|ed)|climb(?:ed)?)\b/i.test(value)) return 'change';
  if (/\bspread\b/i.test(value)) return 'spread';
  if (/\b(?:price|priceusd|quote|bid|ask|mid|close|open|mark)\b/i.test(value)) return 'price';
  return null;
}

/** Asset tickers a text names (BTC, ETH, SOL by name or ticker, plus other upper-case tickers). */
export function assetNames(value) {
  const names = { bitcoin: 'BTC', btc: 'BTC', ethereum: 'ETH', eth: 'ETH', solana: 'SOL', sol: 'SOL' };
  const text = String(value ?? '').replaceAll('_', ' ');
  const known = [...text.matchAll(/\b(BTC|Bitcoin|ETH|Ethereum|SOL|Solana)\b/gi)].map(m => names[m[1].toLowerCase()]);
  const excluded = new Set(['USD','USDC','USDT','EUR','GBP','CAD','JPY','BTC','ETH','SOL','API','ETF','APR','APY','BPS','ROI','PnL','THE','AND','FOR','FROM','DATA','PRICE']);
  return [...new Set([...known,...[...text.matchAll(/\b[A-Z]{2,8}\b/g)].map(m=>m[0]).filter(word=>!excluded.has(word))])];
}

// Spelled-out phrases a visual may use when the field was measured this turn; the verbatim
// phrase keeps an unrelated "half" (price = 0.5) out. Add a row, don't change the check.
const SPELLED_ALLOWED = Object.freeze([
  { field: 'queue_ahead_fraction', value: 0.5, phrase: /\bhalf the displayed queue ahead\b/i },
]);

/** The numbers this turn's research tools returned, and the person typed. */
export function createMeasuredValues() {
  const values = [];
  const spelled = new Set();
  let sorted = null;
  const push = value => {
    if (values.length >= MAX_MEASURED || !Number.isFinite(value)) return;
    values.push(value);
    sorted = null;
  };
  function add(payload) {
    const stack = [[payload, 0]];
    while (stack.length && values.length < MAX_MEASURED) {
      const [value, depth] = stack.pop();
      if (typeof value === 'number') push(value);
      else if (typeof value === 'string') {
        if (DECIMAL_STRING.test(value.trim())) push(Number(value));
        else if (/^[a-z][a-z_]*_\d+$/i.test(value)) push(+value.split('_').pop());
        else if (value.length <= 4000) for (const n of numeralsIn(value)) push(n.value * n.scale);
      } else if (value && typeof value === 'object' && depth < 16) {
        for (const s of SPELLED_ALLOWED) if (value[s.field] === s.value) spelled.add(s.phrase);
        for (const item of Array.isArray(value) ? value : Object.values(value)) stack.push([item, depth + 1]);
      }
    }
  }
  function addText(text) {
    for (const n of numeralsIn(text)) { push(n.value * n.scale); if (n.percent) push(n.value / 100); }
  }
  function near(target, tolerance) {
    sorted ??= Float64Array.from(values).sort();
    let lo = 0, hi = sorted.length;
    while (lo < hi) { const mid = (lo + hi) >> 1; if (sorted[mid] < target - tolerance) lo = mid + 1; else hi = mid; }
    return lo < sorted.length && sorted[lo] <= target + tolerance;
  }
  // Unsigned amounts can describe a loss; percentages can represent measured fractions.
  function has(shown, decimals = 0, scale = 1, percent = false, signed = shown < 0) {
    const tolerance = 0.5 * 10 ** -decimals * scale * (1 + 1e-9) + Math.abs(shown * scale) * 1e-12;
    const target = shown * scale;
    const match = (t, tol) => near(t, tol) || (!signed && near(-t, tol));
    if (match(target, tolerance)) return true;
    return percent && match(target / 100, tolerance / 100);
  }
  /** Is there a measured value within `fraction` of `target` (either sign)? */
  function within(target, fraction) {
    const tolerance = Math.abs(target) * fraction;
    return near(target, tolerance) || near(-target, tolerance);
  }
  return { add, addText, has, within, get spelledAllowed() { return [...spelled]; }, get size() { return values.length; } };
}

const decimalsOf = value => {
  const text = String(value);
  if (/e/i.test(text)) return 12;
  const dot = text.indexOf('.');
  return dot < 0 ? 0 : text.length - dot - 1;
};

const exempt = n => n.scale === 1 && !n.percent && !n.unit && n.decimals === 0 && Math.abs(n.value) <= 10;

/**
 * A chart axis label, not a claim: inside SVG text, a whole number of at least
 * 10 with at most two significant figures (75,000, 80k, 120), no unit or
 * percent, within 5% of something measured.
 */
const isAxisLabel = (figure, measured) => {
  if (figure.percent || figure.unit || figure.decimals || figure.signed) return false;
  const value = Math.abs(figure.value * figure.scale);
  if (!Number.isInteger(value) || value < 10) return false;
  if (String(value).replace(/0+$/, '').length > 2) return false;
  return measured.within(value, 0.05);
};

/** The figures shown that no tool measured, as written. */
function unmeasured(figures, measured) {
  const missing = [];
  for (const figure of figures) {
    if (exempt(figure)) continue;
    if (figure.axis && isAxisLabel(figure, measured)) continue;
    if (!measured.has(figure.value, figure.decimals, figure.scale, figure.percent, figure.signed)) missing.push(figure.text);
    if (missing.length >= 8) break;
  }
  return [...new Set(missing)];
}

/** Every figure in a structured argument: JSON numbers and numerals in strings. */
function figuresInArguments(value, skipKeys, { percent = false } = {}) {
  const figures = [], words = [];
  const stack = [[value, '', 0]];
  while (stack.length && figures.length < 20_000) {
    const [item, key, depth] = stack.pop();
    if (depth === 1 && skipKeys.has(key)) continue; // skipped only at the top level
    if (typeof item === 'number' && Number.isFinite(item)) figures.push({ text: String(item), value: item, decimals: decimalsOf(item), scale: 1, percent, signed: item < 0, unit: false });
    else if (typeof item === 'string') { figures.push(...numeralsIn(item)); words.push(item); }
    else if (item && typeof item === 'object') for (const [k, v] of Object.entries(item)) stack.push([v, Array.isArray(item) ? key : k, depth + 1]);
  }
  return { figures, words };
}

// --- HTML as the browser shows it ---

const NAMED = { nbsp: ' ', minus: '-', amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", percnt: '%', dollar: '$', period: '.', comma: ',', num: '#', plus: '+', colon: ':' };
const decodeEntities = text => text
  .replace(/&#x([0-9a-f]+);?/gi, (_, hex) => String.fromCodePoint(parseInt(hex, 16)))
  .replace(/&#(\d+);?/g, (_, dec) => String.fromCodePoint(Number(dec)))
  .replace(/&([a-z]+);/gi, (_, name) => NAMED[name.toLowerCase()] ?? '');
const INLINE = /<\/?(?:span|b|i|em|strong|sub|sup|small|big|a|u|s|mark|abbr|code|tspan|font|wbr|bdi|bdo|q|cite|var|kbd|samp|time|data)\b[^>]*>/gi;
const SCRIPT = /<script\b([^>]*)>([\s\S]*?)<\/script\s*>/gi;
const STYLE = /<style\b[^>]*>([\s\S]*?)<\/style\s*>/gi;
const TEXT_ATTRIBUTES = /\s(?:title|alt|aria-label|aria-valuetext|aria-description|placeholder|value|label|data-[\w-]+)\s*=\s*(["'])([\s\S]*?)\1/gi;
const STYLE_ATTRIBUTE = /\sstyle\s*=\s*(["'])([\s\S]*?)\1/gi;
const CSS_CONTENT = /content\s*:\s*(["'])((?:(?!\1)[^\\]|\\.)*)\1/gi;
const DATA_URL = /data:([\w.+-]+\/[\w.+-]+)?((?:;[\w-]+=[^;,]*)*)(;base64)?,([^"'()\s>]*)/gi;
const LAYOUT_KEY = String.raw`(?:width|height|margin\w*|padding\w*|top|right|bottom|left|fontSize|font-size|lineHeight|line-height|opacity|duration|delay|radius|innerRadius|outerRadius|strokeWidth|stroke-width|ticks|tickSize|tickPadding|letterSpacing|gap|zIndex|z-index)`;
const LAYOUT_LITERAL = new RegExp(String.raw`(?:\b${LAYOUT_KEY}\s*[:=]\s*|attr\(\s*['"]${LAYOUT_KEY}['"]\s*,\s*|\.(?:ticks|tickSize|tickPadding|duration|delay)\(\s*)(-?\d+(?:\.\d+)?)`, 'g');

function figuresInScript(code, json) {
  const figures = [], words = [];
  const strings = [];
  // String literals first: their text is read as text; colours are not figures.
  const layoutName = new RegExp(String.raw`^${LAYOUT_KEY}$`);
  const withoutStrings = code.replace(/(['"`])((?:(?!\1)[^\\]|\\.)*)\1/g, (_, quote, text) => {
    if (layoutName.test(text)) return `"${text}"`; // attr('height', 320): keep the key so the literal reads as layout
    if (!/^\s*(?:#|rgba?\(|hsla?\(|var\()/i.test(text)) strings.push(text);
    return '""';
  });
  for (const text of strings) { figures.push(...numeralsIn(text)); words.push(text); }
  if (json) {
    for (const [literal] of withoutStrings.matchAll(/-?\d+(?:\.\d+)?(?:[eE][-+]?\d+)?/g)) figures.push({ text: literal, value: Number(literal), decimals: decimalsOf(literal), scale: 1, percent: false, signed: literal.startsWith('-'), unit: false });
    return { figures, words };
  }
  const layout = new Set([...withoutStrings.matchAll(LAYOUT_LITERAL)].map(match => match.index + match[0].length - match[1].length));
  // Literals inside axis.tickValues([...]) are axis labels, held to the same rule as SVG text.
  const ticks = [...withoutStrings.matchAll(/tickValues\(\s*\[([^\]]*)\]/g)].map(match => [match.index, match.index + match[0].length]);
  for (const match of withoutStrings.matchAll(/(?<![\w.$])-?\d+(?:\.\d+)?(?![\w.])/g)) {
    if (layout.has(match.index)) continue;
    const literal = match[0];
    const axis = ticks.some(([start, end]) => match.index >= start && match.index < end);
    figures.push({ text: literal, value: Number(literal), decimals: decimalsOf(literal), scale: 1, percent: false, signed: literal.startsWith('-'), unit: false, axis });
  }
  return { figures, words };
}

/** The figures (and words) an HTML page shows, read as a browser renders it. */
function figuresInHtml(html, depth = 0) {
  const figures = [], words = [], refusals = [];
  html = String(html);
  for (const [, attributes, code] of html.matchAll(SCRIPT)) {
    const read = figuresInScript(code, /type\s*=\s*["']?application\/(?:ld\+)?json/i.test(attributes));
    figures.push(...read.figures); words.push(...read.words);
  }
  for (const [, css] of html.matchAll(STYLE)) for (const [, , text] of css.matchAll(CSS_CONTENT)) { figures.push(...numeralsIn(text)); words.push(text); }
  for (const [, , css] of html.matchAll(STYLE_ATTRIBUTE)) for (const [, , text] of css.matchAll(CSS_CONTENT)) { figures.push(...numeralsIn(text)); words.push(text); }
  for (const [, , value] of html.matchAll(TEXT_ATTRIBUTES)) { const text = decodeEntities(value); figures.push(...numeralsIn(text)); words.push(text); }
  for (const [, type = '', , base64, body] of html.matchAll(DATA_URL)) {
    if (/svg|html|text/i.test(type) && depth < 2) {
      let decoded = '';
      try { decoded = base64 ? Buffer.from(body, 'base64').toString('utf8') : decodeURIComponent(body); } catch { refusals.push('a data: URL that does not decode'); continue; }
      const inner = figuresInHtml(decoded, depth + 1);
      figures.push(...inner.figures); words.push(...inner.words); refusals.push(...inner.refusals);
    } else if (/^image\//i.test(type)) refusals.push(`a ${type} data URL, whose text cannot be checked`);
  }
  // SVG <text>/<tspan> content: axis labels are allowed there, nowhere else.
  for (const [, inner] of html.matchAll(/<text\b[^>]*>([\s\S]*?)<\/text\s*>/gi)) {
    const text = decodeEntities(inner.replace(INLINE, '').replace(/<[^>]*>/g, ' '));
    for (const figure of numeralsIn(text)) figures.push({ ...figure, axis: true });
    words.push(text);
  }
  const visible = decodeEntities(html
    .replace(SCRIPT, ' ').replace(STYLE, ' ').replace(/<!--[\s\S]*?-->/g, ' ')
    .replace(/<text\b[^>]*>[\s\S]*?<\/text\s*>/gi, ' ')
    .replace(INLINE, '')
    .replace(/<[^>]*>/g, ' '));
  figures.push(...numeralsIn(visible)); words.push(visible);
  return { figures, words, refusals };
}

/**
 * Why `name` may not show these `args`, or null when every figure in them was
 * measured. Only the three model-written visual tools are checked.
 */
export function visualProblem(name, args, measured) {
  if (!args || typeof args !== 'object') return null;
  let read, refusals = [];
  if (name === 'visualize_data') {
    if (args.kind === 'cost_simulator') return null; // labelled illustrative hosting model
    // Suggestions are follow-up questions and assumptions are labelled what-ifs;
    // neither states a measurement. Skipped only at the top level.
    read = figuresInArguments(args, new Set(['kind', 'moving_average', 'source_url', 'observed_at', 'suggestions', 'assumptions', 'evidence_id', 'path', 'measure', 'columns']), { percent: /%|percent|pct/i.test(String(args.unit ?? '')) });
  } else if (name === 'create_pdf_report') {
    if (args.illustrative === true) return null;
    read = figuresInArguments({ title: args.title, sections: args.sections }, new Set());
  } else if (name === 'html_render') {
    const title = String(args.title ?? '');
    const page = figuresInHtml(args.html ?? '');
    read = { figures: [...numeralsIn(title), ...page.figures], words: [title, ...page.words] };
    refusals = page.refusals;
  } else return null;
  const problems = [];
  if (refusals.length) problems.push(`it contains ${[...new Set(refusals)].join(', ')}`);
  const spelledAllowed = name === 'visualize_data' ? measured.spelledAllowed : [];
  if (read.words.some(word => spelledQuantity(word) && !spelledAllowed.some(re => re.test(word)))) problems.push('it spells out a number in words, which cannot be checked against tool results');
  const missing = unmeasured(read.figures, measured);
  if (missing.length) problems.push(`it shows numbers no research tool returned in this turn: ${missing.join(', ')}`);
  if (!problems.length) return null;
  return `This visual was refused: ${problems.join('; ')}. Copy figures exactly from tool results (rounding is fine), leave out ones you cannot source, or mark the content illustrative where the tool allows it.`;
}

export const GROUNDED_VISUAL_TOOLS = Object.freeze(['visualize_data', 'create_pdf_report', 'html_render']);
const RULE = ' Every figure shown must be copied from a research tool result in this turn or from the question; others are refused.';

/**
 * Replace the visual tools in `tools` (in place) with versions that refuse
 * unmeasured figures. `measured` is read when each call runs, so tool results
 * added later in the turn count.
 */
export function guardVisualTools(tools, measured, { evidence, refs } = {}) {
  for (const [index, tool] of tools.entries()) {
    if (!GROUNDED_VISUAL_TOOLS.includes(tool?.name)) continue;
    tools[index] = {
      ...tool,
      description: tool.description + RULE,
      handler: args => {
        if (refs) { const T = /\{\{value:[a-z]+\}\}/g, s = JSON.stringify(args).replace(T, t => JSON.stringify(String(refs.value(t) ?? t)).slice(1, -1)), left = s.match(T); if (left) throw Error(`This visual was refused: ${left[0]} was not issued in this turn.`); args = JSON.parse(s); }
        if (args?.evidence_id && evidence) try { measured.add(evidence.get(args.evidence_id).payload); } catch {} // tests/visual-evidence-grounding
        const problem = visualProblem(tool.name, args, measured);
        if (problem) throw new Error(problem);
        return tool.handler(args);
      },
    };
  }
  return tools;
}
