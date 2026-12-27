'use strict';

const fs = require('fs');
const http = require('http');
const https = require('https');
const path = require('path');

const API_TIMEOUT_MS = 28000;
const DEFAULT_GEMINI_MODEL = 'gemini-flash-latest';
const GEMINI_FALLBACK_MODELS = [
  'gemini-flash-latest',
  'gemini-3-flash-preview',
  'gemini-flash-lite-latest',
  'gemini-3.1-flash-lite'
];
const DEFAULT_OPENAI_MODEL = 'gpt-4o-mini';

const CATEGORIES = [
  'Spiele',
  'Programme & Tools',
  'Ordner & Projekte',
  'Medien & Screenshots',
  'Dokumente',
  'Sonstiges'
];

// ============================================================================
// 1. Safe Math Expression Evaluator (Zero eval / new Function)
// ============================================================================

function safeEvaluateMath(rawExpr) {
  if (!rawExpr || typeof rawExpr !== 'string') return null;

  let expr = rawExpr
    .trim()
    .replace(/×/g, '*')
    .replace(/÷/g, '/')
    .replace(/[–—]/g, '-')
    .replace(/\*\*/g, '^')
    .replace(/\bpi\b/gi, String(Math.PI))
    .replace(/\be\b/g, String(Math.E));

  // Normalize German decimal commas inside numbers (e.g. "12,5 + 3,25")
  expr = expr.replace(/(\d),(\d)/g, '$1.$2');

  // Support "19% von 240" or "20% of 85"
  const pctOfMatch = expr.match(/^(-?\d+(?:\.\d+)?)\s*%\s*(?:von|of)\s*(-?\d+(?:\.\d+)?)$/i);
  if (pctOfMatch) {
    const pct = parseFloat(pctOfMatch[1]);
    const base = parseFloat(pctOfMatch[2]);
    return (pct / 100) * base;
  }

  // Support "240 + 19%" or "240 - 10%"
  const pctDeltaMatch = expr.match(/^(-?\d+(?:\.\d+)?)\s*([+-])\s*(-?\d+(?:\.\d+)?)\s*%$/);
  if (pctDeltaMatch) {
    const base = parseFloat(pctDeltaMatch[1]);
    const sign = pctDeltaMatch[2] === '-' ? -1 : 1;
    const pct = parseFloat(pctDeltaMatch[3]);
    return base * (1 + sign * (pct / 100));
  }

  // Tokenize
  const tokens = [];
  let i = 0;
  while (i < expr.length) {
    const ch = expr[i];
    if (/\s/.test(ch)) {
      i++;
      continue;
    }
    if (/\d|\./.test(ch)) {
      let numStr = '';
      let dotCount = 0;
      while (i < expr.length && (/\d/.test(expr[i]) || expr[i] === '.')) {
        if (expr[i] === '.') dotCount++;
        if (dotCount > 1) return null;
        numStr += expr[i++];
      }
      if (numStr === '.') return null;
      tokens.push({ type: 'num', value: parseFloat(numStr) });
      continue;
    }
    if (/[a-zA-Z]/.test(ch)) {
      let ident = '';
      while (i < expr.length && /[a-zA-Z0-9_]/.test(expr[i])) {
        ident += expr[i++];
      }
      tokens.push({ type: 'ident', value: ident.toLowerCase() });
      continue;
    }
    if ('+-*/^()%'.includes(ch)) {
      tokens.push({ type: 'op', value: ch });
      i++;
      continue;
    }
    return null;
  }

  if (tokens.length === 0) return null;

  let pos = 0;
  const peek = () => tokens[pos] || null;
  const consume = () => tokens[pos++];

  const MATH_FUNCS = {
    sqrt: (x) => Math.sqrt(x),
    abs: (x) => Math.abs(x),
    round: (x) => Math.round(x),
    floor: (x) => Math.floor(x),
    ceil: (x) => Math.ceil(x),
    sin: (x) => Math.sin((x * Math.PI) / 180),
    cos: (x) => Math.cos((x * Math.PI) / 180),
    tan: (x) => Math.tan((x * Math.PI) / 180),
    log: (x) => Math.log10(x),
    ln: (x) => Math.log(x)
  };

  function parseExpression() {
    let left = parseTerm();
    while (peek() && peek().type === 'op' && (peek().value === '+' || peek().value === '-')) {
      const op = consume().value;
      const right = parseTerm();
      left = op === '+' ? left + right : left - right;
    }
    return left;
  }

  function parseTerm() {
    let left = parsePower();
    while (peek() && peek().type === 'op' && (peek().value === '*' || peek().value === '/' || peek().value === '%')) {
      const op = consume().value;
      const right = parsePower();
      if (op === '*') left *= right;
      else if (op === '/') {
        if (right === 0) throw new Error('DIV_ZERO');
        left /= right;
      } else {
        left %= right;
      }
    }
    return left;
  }

  function parsePower() {
    let base = parseUnary();
    if (peek() && peek().type === 'op' && peek().value === '^') {
      consume();
      const exp = parsePower();
      base = Math.pow(base, exp);
    }
    return base;
  }

  function parseUnary() {
    if (peek() && peek().type === 'op' && (peek().value === '+' || peek().value === '-')) {
      const op = consume().value;
      const val = parseUnary();
      return op === '-' ? -val : val;
    }
    return parsePrimary();
  }

  function parsePrimary() {
    const tok = peek();
    if (!tok) throw new Error('UNEXPECTED_EOF');

    if (tok.type === 'num') {
      consume();
      if (peek() && peek().type === 'op' && peek().value === '%') {
        consume();
        return tok.value / 100;
      }
      return tok.value;
    }

    if (tok.type === 'ident') {
      consume();
      const fn = MATH_FUNCS[tok.value];
      if (!fn) throw new Error('UNKNOWN_FUNC');
      if (!peek() || peek().value !== '(') throw new Error('MISSING_PAREN');
      consume();
      const arg = parseExpression();
      if (!peek() || peek().value !== ')') throw new Error('MISSING_CLOSE_PAREN');
      consume();
      return fn(arg);
    }

    if (tok.type === 'op' && tok.value === '(') {
      consume();
      const val = parseExpression();
      if (!peek() || peek().value !== ')') throw new Error('MISSING_CLOSE_PAREN');
      consume();
      return val;
    }

    throw new Error('BAD_TOKEN');
  }

  try {
    const result = parseExpression();
    if (pos !== tokens.length || !Number.isFinite(result)) return null;
    return result;
  } catch {
    return null;
  }
}

function formatNumberDe(num) {
  if (!Number.isFinite(num)) return String(num);
  const rounded = Math.abs(num) >= 1e9 || (Math.abs(num) > 0 && Math.abs(num) < 1e-6)
    ? num.toExponential(4)
    : Number(num.toFixed(6));
  return String(rounded).replace('.', ',');
}

// ============================================================================
// 2. Unit Converter (Length, Weight, Temperature, Data, Speed, Time, Volume)
// ============================================================================

const LINEAR_UNIT_GROUPS = [
  {
    name: 'Länge',
    units: {
      mm: 0.001, millimeter: 0.001,
      cm: 0.01, zentimeter: 0.01, centimeter: 0.01,
      m: 1, meter: 1,
      km: 1000, kilometer: 1000,
      in: 0.0254, inch: 0.0254, inches: 0.0254, zoll: 0.0254,
      ft: 0.3048, foot: 0.3048, feet: 0.3048, fuss: 0.3048, 'fuß': 0.3048,
      yd: 0.9144, yard: 0.9144, yards: 0.9144,
      mi: 1609.344, mile: 1609.344, miles: 1609.344, meile: 1609.344, meilen: 1609.344
    }
  },
  {
    name: 'Gewicht',
    units: {
      mg: 0.001, milligramm: 0.001,
      g: 1, gramm: 1, gram: 1,
      kg: 1000, kilogramm: 1000, kilo: 1000,
      t: 1000000, tonne: 1000000, tonnen: 1000000,
      oz: 28.349523125, unze: 28.349523125, unzen: 28.349523125,
      lb: 453.59237, lbs: 453.59237, pfund: 453.59237, pound: 453.59237, pounds: 453.59237
    }
  },
  {
    name: 'Speicher',
    units: {
      b: 1, byte: 1, bytes: 1,
      kb: 1024, kib: 1024,
      mb: 1024 ** 2, mib: 1024 ** 2,
      gb: 1024 ** 3, gib: 1024 ** 3,
      tb: 1024 ** 4, tib: 1024 ** 4
    }
  },
  {
    name: 'Geschwindigkeit',
    units: {
      'm/s': 1, ms_speed: 1,
      'km/h': 1 / 3.6, kmh: 1 / 3.6,
      mph: 0.44704,
      kn: 0.514444, knoten: 0.514444, knots: 0.514444
    }
  },
  {
    name: 'Zeit',
    units: {
      ms: 0.001,
      s: 1, sec: 1, sek: 1, sekunde: 1, sekunden: 1, seconds: 1,
      min: 60, minute: 60, minuten: 60, minutes: 60,
      h: 3600, std: 3600, stunde: 3600, stunden: 3600, hour: 3600, hours: 3600,
      d: 86400, tag: 86400, tage: 86400, day: 86400, days: 86400,
      w: 604800, woche: 604800, wochen: 604800, week: 604800, weeks: 604800
    }
  },
  {
    name: 'Volumen',
    units: {
      ml: 0.001, milliliter: 0.001,
      cl: 0.01,
      l: 1, liter: 1, litre: 1,
      gal: 3.785411784, gallone: 3.785411784, gallonen: 3.785411784,
      cup: 0.2365882365, cups: 0.2365882365
    }
  },
  {
    name: 'Fläche',
    units: {
      cm2: 0.0001, 'cm²': 0.0001,
      m2: 1, 'm²': 1, qm: 1,
      ha: 10000, hektar: 10000,
      km2: 1000000, 'km²': 1000000,
      ft2: 0.09290304, 'ft²': 0.09290304, sqft: 0.09290304
    }
  }
];

function normalizeTempUnit(u) {
  const clean = u.toLowerCase().replace(/^°/, '');
  if (clean === 'c' || clean === 'celsius') return '°C';
  if (clean === 'f' || clean === 'fahrenheit') return '°F';
  if (clean === 'k' || clean === 'kelvin') return 'K';
  return null;
}

function tryUnitConversion(prompt) {
  const cleaned = prompt
    .trim()
    .replace(/^(?:rechne|wandle|konvertiere|convert|wie\s+viel(?:e)?\s+sind)\s+/i, '')
    .replace(/\s+um\s*\??$/i, '')
    .replace(/\?$/, '')
    .trim();

  const match = cleaned.match(
    /^(-?\d+(?:[.,]\d+)?)\s*(°?[a-zA-Zäöüß²/]+)\s+(?:in|to|zu|nach|=)\s+(°?[a-zA-Zäöüß²/]+)$/i
  );
  if (!match) return null;

  const value = parseFloat(match[1].replace(',', '.'));
  const rawFrom = match[2];
  const rawTo = match[3];
  if (!Number.isFinite(value)) return null;

  // Temperature check first
  const tFrom = normalizeTempUnit(rawFrom);
  const tTo = normalizeTempUnit(rawTo);
  if (tFrom && tTo) {
    let celsius = value;
    if (tFrom === '°F') celsius = (value - 32) * (5 / 9);
    else if (tFrom === 'K') celsius = value - 273.15;

    let out = celsius;
    if (tTo === '°F') out = celsius * (9 / 5) + 32;
    else if (tTo === 'K') out = celsius + 273.15;

    return `${formatNumberDe(value)} ${tFrom} = **${formatNumberDe(out)} ${tTo}**`;
  }

  const fromKey = rawFrom.toLowerCase();
  const toKey = rawTo.toLowerCase();

  for (const group of LINEAR_UNIT_GROUPS) {
    if (Object.prototype.hasOwnProperty.call(group.units, fromKey) &&
        Object.prototype.hasOwnProperty.call(group.units, toKey)) {
      const baseValue = value * group.units[fromKey];
      const converted = baseValue / group.units[toKey];
      return `${formatNumberDe(value)} ${rawFrom} = **${formatNumberDe(converted)} ${rawTo}** (${group.name})`;
    }
  }

  return null;
}

// ============================================================================
// 3. Date, Time & Calendar Helpers
// ============================================================================

function getIsoWeekNumber(date) {
  const d = new Date(Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()));
  const dayNum = d.getUTCDay() || 7;
  d.setUTCDate(d.getUTCDate() + 4 - dayNum);
  const yearStart = new Date(Date.UTC(d.getUTCFullYear(), 0, 1));
  return Math.ceil((((d - yearStart) / 86400000) + 1) / 7);
}

function tryDateAndCalendar(prompt) {
  const lower = prompt.toLowerCase().trim();
  const now = new Date();
  const weekdays = ['Sonntag', 'Montag', 'Dienstag', 'Mittwoch', 'Donnerstag', 'Freitag', 'Samstag'];
  const months = [
    'Januar', 'Februar', 'März', 'April', 'Mai', 'Juni',
    'Juli', 'August', 'September', 'Oktober', 'November', 'Dezember'
  ];

  // Countdown to holiday or explicit date
  const countdownMatch = lower.match(/(?:wie\s+viele\s+tage|tage\s+bis|countdown|days\s+until)\s+(?:bis\s+)?(.+?)(?:\?|$)/i);
  if (countdownMatch) {
    const targetRaw = countdownMatch[1].trim();
    let targetDate = null;
    let label = targetRaw;

    if (/weihnacht|christmas/i.test(targetRaw)) {
      targetDate = new Date(now.getFullYear(), 11, 24);
      if (targetDate < now) targetDate = new Date(now.getFullYear() + 1, 11, 24);
      label = 'Heiligabend (24.12.)';
    } else if (/silvester|new\s*year'?s\s*eve/i.test(targetRaw)) {
      targetDate = new Date(now.getFullYear(), 11, 31);
      if (targetDate < now) targetDate = new Date(now.getFullYear() + 1, 11, 31);
      label = 'Silvester (31.12.)';
    } else if (/neujahr|new\s*year/i.test(targetRaw)) {
      targetDate = new Date(now.getFullYear() + 1, 0, 1);
      label = `Neujahr (01.01.${now.getFullYear() + 1})`;
    } else {
      const deDate = targetRaw.match(/^(\d{1,2})\.(\d{1,2})\.(?:(\d{2,4}))?$/);
      const isoDate = targetRaw.match(/^(\d{4})-(\d{1,2})-(\d{1,2})$/);
      if (deDate) {
        const d = parseInt(deDate[1], 10);
        const m = parseInt(deDate[2], 10) - 1;
        let y = deDate[3] ? parseInt(deDate[3], 10) : now.getFullYear();
        if (y < 100) y += 2000;
        targetDate = new Date(y, m, d);
        if (!deDate[3] && targetDate < now) targetDate = new Date(y + 1, m, d);
        label = `${String(d).padStart(2, '0')}.${String(m + 1).padStart(2, '0')}.${targetDate.getFullYear()}`;
      } else if (isoDate) {
        targetDate = new Date(parseInt(isoDate[1], 10), parseInt(isoDate[2], 10) - 1, parseInt(isoDate[3], 10));
        label = targetRaw;
      }
    }

    if (targetDate && !Number.isNaN(targetDate.getTime())) {
      const todayMid = new Date(now.getFullYear(), now.getMonth(), now.getDate());
      const diffDays = Math.round((targetDate - todayMid) / 86400000);
      if (diffDays === 0) return `**Heute** ist ${label}!`;
      if (diffDays > 0) return `Bis **${label}** sind es noch **${diffDays} ${diffDays === 1 ? 'Tag' : 'Tage'}**.`;
      return `**${label}** liegt **${Math.abs(diffDays)} ${Math.abs(diffDays) === 1 ? 'Tag' : 'Tage'}** zurück.`;
    }
  }

  const isDateQuery = /\b(wie\s+spät|uhrzeit|welches\s+datum|datum\s+heute|kalenderwoche|welche\s+kw|wochentag|welcher\s+tag|what\s+time|what\s+date|week\s+number|today'?s\s+date)\b/i.test(lower)
    || /^(zeit|uhr|datum|heute|kw|time|date|today)\??$/i.test(lower);

  if (!isDateQuery) return null;

  const hh = String(now.getHours()).padStart(2, '0');
  const mm = String(now.getMinutes()).padStart(2, '0');
  const dayName = weekdays[now.getDay()];
  const dateStr = `${now.getDate()}. ${months[now.getMonth()]} ${now.getFullYear()}`;
  const kw = getIsoWeekNumber(now);
  const startOfYear = new Date(now.getFullYear(), 0, 1);
  const dayOfYear = Math.floor((now - startOfYear) / 86400000) + 1;

  return `Aktuell ist **${hh}:${mm} Uhr** – **${dayName}, ${dateStr}** (KW **${kw}**, Tag ${dayOfYear} des Jahres).`;
}

// ============================================================================
// 4. Local Text Tools (Word Count, Cleanup, Summarizer, Note Formatting)
// ============================================================================

const STOPWORDS = new Set([
  'der', 'die', 'das', 'ein', 'eine', 'einer', 'einem', 'einen', 'und', 'oder', 'aber', 'denn',
  'ich', 'du', 'er', 'sie', 'es', 'wir', 'ihr', 'ist', 'sind', 'war', 'waren', 'sein', 'hat',
  'haben', 'hatte', 'wird', 'werden', 'wurde', 'mit', 'von', 'zu', 'zur', 'zum', 'in', 'im',
  'an', 'am', 'auf', 'für', 'bei', 'nach', 'über', 'unter', 'aus', 'vor', 'durch', 'als', 'wie',
  'auch', 'nicht', 'nur', 'noch', 'schon', 'sehr', 'mehr', 'dass', 'so', 'dann', 'wenn', 'weil',
  'the', 'and', 'for', 'that', 'this', 'with', 'from', 'are', 'was', 'were', 'have', 'has', 'had',
  'not', 'but', 'you', 'your', 'can', 'will', 'all', 'one', 'about', 'into', 'out', 'use'
]);

function summarizeTextLocal(text) {
  const clean = text.replace(/\s+/g, ' ').trim();
  const sentences = clean.split(/(?<=[.!?])\s+/).map((s) => s.trim()).filter(Boolean);
  if (sentences.length <= 2) {
    return `**Kurzfassung:**\n- ${clean}`;
  }

  const freq = new Map();
  const tokenize = (s) =>
    s.toLowerCase().replace(/[^a-zäöüß0-9\s]/gi, ' ').split(/\s+/).filter((w) => w.length > 2 && !STOPWORDS.has(w));

  for (const s of sentences) {
    for (const word of tokenize(s)) {
      freq.set(word, (freq.get(word) || 0) + 1);
    }
  }

  const scored = sentences.map((sentence, idx) => {
    const words = tokenize(sentence);
    const tfScore = words.reduce((acc, w) => acc + (freq.get(w) || 0), 0) / Math.max(1, Math.sqrt(words.length));
    const positionBoost = idx === 0 ? 1.25 : idx === sentences.length - 1 ? 1.1 : 1.0;
    return { idx, sentence, score: tfScore * positionBoost };
  });

  const keepCount = Math.min(3, Math.max(2, Math.ceil(sentences.length * 0.35)));
  const top = scored
    .sort((a, b) => b.score - a.score)
    .slice(0, keepCount)
    .sort((a, b) => a.idx - b.idx);

  const origWords = clean.split(/\s+/).length;
  const summaryWords = top.map((t) => t.sentence).join(' ').split(/\s+/).length;
  const bullets = top.map((t) => `- ${t.sentence}`).join('\n');

  return `**Zusammenfassung** (${origWords} → ${summaryWords} Wörter):\n${bullets}`;
}

function tryTextUtilities(prompt) {
  // 1. Word / Character count
  const countMatch = prompt.match(/^(?:wörter\s+zählen|zeichen\s+zählen|word\s*count|text\s*stats?|zähle)\s*[:\-]?\s*([\s\S]+)$/i);
  if (countMatch) {
    const body = countMatch[1].trim();
    const words = body ? body.split(/\s+/).filter(Boolean) : [];
    const charsWithSpaces = body.length;
    const charsNoSpaces = body.replace(/\s/g, '').length;
    const lines = body ? body.split(/\r?\n/).length : 0;
    const sentences = body ? body.split(/[.!?]+/).filter((s) => s.trim().length > 0).length : 0;
    const readSec = Math.max(1, Math.round((words.length / 200) * 60));
    const readLabel = readSec < 60 ? `${readSec} Sek.` : `${Math.ceil(readSec / 60)} Min.`;
    return (
      `**Text-Analyse:**\n` +
      `- Wörter: **${words.length}**\n` +
      `- Zeichen: **${charsWithSpaces}** (${charsNoSpaces} ohne Leerzeichen)\n` +
      `- Sätze: **${sentences}** · Zeilen: **${lines}**\n` +
      `- Geschätzte Lesezeit: **~${readLabel}**`
    );
  }

  // 2. Summarize
  const sumMatch = prompt.match(/^(?:zusammenfassen|kurzfassung|fasse\s+zusammen|summarize|summary|tldr)\s*[:\-]?\s*([\s\S]+)$/i);
  if (sumMatch && sumMatch[1].trim().length >= 20) {
    return summarizeTextLocal(sumMatch[1].trim());
  }

  // 3. Text Cleanup
  const cleanMatch = prompt.match(/^(?:text\s+bereinigen|bereinigen|text\s+aufräumen|clean\s+text|leerzeichen\s+entfernen|duplikate\s+entfernen)\s*[:\-]?\s*([\s\S]+)$/i);
  if (cleanMatch) {
    const raw = cleanMatch[1];
    const dedupe = /duplikate/i.test(prompt);
    let lines = raw
      .split(/\r?\n/)
      .map((line) => line.replace(/[ \t]+/g, ' ').replace(/\s+([.,!?;:])/g, '$1').trim())
      .filter((line, idx, arr) => !(line === '' && arr[idx - 1] === ''));
    if (dedupe) {
      const seen = new Set();
      lines = lines.filter((l) => {
        const key = l.toLowerCase();
        if (!key || seen.has(key)) return false;
        seen.add(key);
        return true;
      });
    }
    const cleaned = lines.join('\n').trim();
    return `**Bereinigter Text:**\n${cleaned}`;
  }

  // 4. Note / Checklist Formatting
  const noteMatch = prompt.match(/^(?:notiz\s+formatieren|notiz|todo|to-?do|checkliste|checklist|format\s+note|liste\s+machen)\s*[:\-]?\s*([\s\S]+)$/i);
  if (noteMatch) {
    const raw = noteMatch[1].trim();
    const parts = raw
      .split(/\r?\n|;|,(?=\s*[^\d])/)
      .map((p) => p.replace(/^[\-\*•\d.)\s]+/, '').trim())
      .filter(Boolean);
    if (parts.length === 0) return null;
    const items = parts.map((p) => `- [ ] ${p.charAt(0).toUpperCase()}${p.slice(1)}`).join('\n');
    return `**Formatierte Checkliste (${parts.length} Punkte):**\n${items}`;
  }

  return null;
}

// ============================================================================
// 5. Desktop Commands & DeskPulse Tips (Local Mode)
// ============================================================================

function tryDesktopCommandOrTip(prompt, context = {}) {
  const lower = prompt.toLowerCase().trim();
  const ctx = context && typeof context === 'object' ? context : {};

  // Auto-sort / classify desktop
  if (/(desktop|icons?)\s*(auto[\s-]*)?(sortier|aufräum|organis|klassifiz)|organize\s+desktop|auto[\s-]*sort/i.test(lower)) {
    return {
      answer: 'Ich kann deine unsortierten Desktop-Icons automatisch in passende Kacheln (Spiele, Programme, Ordner, Medien, Dokumente) einordnen. Starte **Smart Sort** im Studio oder klicke auf die Aktion.',
      action: { type: 'classify-desktop' }
    };
  }

  // Clean Desktop / Toggle Fences
  if (/(kacheln|fences?)\s*(ausblend|versteck|anzeig|zeig|umschalt|hide|show|toggle)|clean\s+desktop/i.test(lower)) {
    return {
      answer: 'Mit **Alt+D** blendest du alle DeskPulse-Kacheln & Widgets sofort ein oder aus (Clean Desktop).',
      action: { type: 'toggle-fences' }
    };
  }

  // Draw new fence
  if (/(neue\s+kachel|kachel\s+(erstellen|zeichnen|hinzufügen)|new\s+fence|draw\s+fence)/i.test(lower)) {
    return {
      answer: 'Drücke **Alt+N** oder ziehe direkt ein Rechteck auf dem Desktop, um eine neue Kachel zu zeichnen.',
      action: { type: 'draw-fence' }
    };
  }

  // Gaming mode
  if (/(gaming[\s-]*modus|gaming[\s-]*mode|spielmodus)/i.test(lower)) {
    return {
      answer: 'Der **Gaming-Modus** reduziert Hintergrund-Effekte und versteckt das Dock im Vollbild für maximale FPS.',
      action: { type: 'toggle-gaming-mode' }
    };
  }

  // Wallpaper accent sync
  if (/(wallpaper[\s-]*(farbe|akzent|sync)|akzent\s+synchronisier|accent\s+sync)/i.test(lower)) {
    return {
      answer: 'Die **Wallpaper-Akzent-Synchronisation** extrahiert automatisch die lebendigste Hauptfarbe deines Hintergrundbildes für Kacheln, Dock & Widgets.',
      action: { type: 'sync-wallpaper-accent' }
    };
  }

  // Theme switch
  if (/(theme|design|modus|mode)\s*(wechsel|ändern|umschalt|switch|set)?/i.test(lower) ||
      /\b(nordic\s*light|obsidian|midnight\s*neon|cyberpunk|emerald|glass\s*dark|studio\s*warm|dark\s*mode|light\s*mode|helles\s+theme|dunkles\s+theme)\b/i.test(lower)) {
    let themeId = null;
    if (/nordic|light\s*mode|hell/i.test(lower)) themeId = 'nordic-light';
    else if (/obsidian|oled/i.test(lower)) themeId = 'obsidian-oled';
    else if (/cyberpunk|pink/i.test(lower)) themeId = 'cyberpunk-neon';
    else if (/midnight|neon|violett|lila/i.test(lower)) themeId = 'midnight-neon';
    else if (/emerald|grün|carbon/i.test(lower)) themeId = 'emerald-carbon';
    else if (/warm|amber|orange/i.test(lower)) themeId = 'studio-warm';
    else if (/minimal|clean/i.test(lower)) themeId = 'minimal-clean';
    else if (/glass|frosted|dark\s*mode|dunkel/i.test(lower)) themeId = 'glass-dark';

    if (themeId) {
      return {
        answer: `Wechsle zum Theme **${themeId}**. Tipp: Im Studio kannst du außerdem den automatischen Tag-/Nacht-Zeitplan aktivieren.`,
        action: { type: 'apply-theme', themeId }
      };
    }
  }

  // Quick system/app triggers
  if (/(screenshot|bildschirmfoto|snipping)/i.test(lower)) {
    return {
      answer: 'Screenshot-Werkzeug (Snipping Tool) bereit – alternativ direkt per **Win+Shift+S**.',
      action: { type: 'system-action', id: 'snipping-tool' }
    };
  }
  if (/(control\s*center|kontrollfeld)/i.test(lower)) {
    return {
      answer: 'Das **Kontrollfeld** öffnest du jederzeit mit **Alt+C** (Lautstärke, Helligkeit, Medien, Themes & Quick-Actions).',
      action: { type: 'open-control-center' }
    };
  }
  if (/(spotlight|schnellsuche)/i.test(lower)) {
    return {
      answer: 'Die **Spotlight-Suche** öffnest du per **Alt+Space** für Apps, Windows-Einstellungen & Schnellbefehle.',
      action: { type: 'open-spotlight' }
    };
  }

  // Context status check
  if (/\b(status|übersicht|wie\s+viele\s+kacheln|systemstatus|mein\s+desktop)\b/i.test(lower)) {
    const parts = [];
    if (ctx.themeId) parts.push(`Theme: **${ctx.themeId}**`);
    if (typeof ctx.fenceCount === 'number') parts.push(`Kacheln: **${ctx.fenceCount}**`);
    if (typeof ctx.widgetCount === 'number') parts.push(`Aktive Widgets: **${ctx.widgetCount}**`);
    if (ctx.stats && typeof ctx.stats.cpuPercent === 'number') {
      parts.push(`CPU: **${ctx.stats.cpuPercent}%** · RAM: **${ctx.stats.memPercent}%**`);
    }
    const details = parts.length > 0 ? parts.join(' · ') : 'DeskPulse Studio läuft stabil im lokalen Modus.';
    return {
      answer: `**DeskPulse Status:** ${details}`,
      action: null
    };
  }

  // Tips / Shortcuts / Help about DeskPulse
  if (/(tipp|tips?|shortcut|hotkey|tastenkürzel|tastenkombination|backup|deskpulse)/i.test(lower)) {
    return {
      answer:
        '**DeskPulse Studio Tipps & Shortcuts:**\n' +
        '- **Alt+Space**: Spotlight-Suche & Schnellbefehle\n' +
        '- **Alt+C**: Kontrollfeld (Audio, Medien, Themes, System)\n' +
        '- **Alt+D**: Clean Desktop (Kacheln & Widgets ein-/ausblenden)\n' +
        '- **Alt+N**: Neue Kachel direkt auf dem Desktop zeichnen\n' +
        '- **Kacheln docken**: Ziehe Kacheln magnetisch aneinander und sperre Layouts mit 🔒\n' +
        '- **Auto-Theme**: Im Studio Tag/Nacht-Wechsel & Wallpaper-Akzent-Sync aktivieren',
      action: null
    };
  }

  return null;
}

function runLocalAssistant(prompt, context = {}) {
  const trimmed = String(prompt || '').trim();
  const lower = trimmed.toLowerCase();

  if (!trimmed || /^(hallo|hi|hey|moin|servus|hilfe|help|was\s+kannst\s+du|befehle)\b[!.?]*$/i.test(lower)) {
    return {
      ok: true,
      mode: 'local',
      provider: 'local',
      model: 'deskpulse-local',
      action: null,
      answer:
        'Hallo! Ich bin dein **DeskPulse AI-Assistent** (100% offline & sofort bereit):\n' +
        '- **Rechnen**: z. B. `(125 + 45) * 2`, `19% von 240`, `sqrt(144)`\n' +
        '- **Umrechnen**: z. B. `100 km in meilen`, `25 c in f`, `16 gb in mb`\n' +
        '- **Datum & Kalender**: z. B. `Welche KW ist heute?`, `Wie viele Tage bis Weihnachten?`\n' +
        '- **Text-Tools**: `Zusammenfassen: ...`, `Wörter zählen: ...`, `Text bereinigen: ...`, `Checkliste: ...`\n' +
        '- **Desktop-Befehle**: z. B. `Desktop sortieren`, `Theme wechseln zu Nordic Light`, `Gaming-Modus`, `Shortcuts`\n' +
        '_Optional kannst du im Studio einen Gemini- oder OpenAI-API-Key für freie KI-Chats hinterlegen._'
    };
  }

  // 1. Text utilities (explicit prefixed commands)
  const textResult = tryTextUtilities(trimmed);
  if (textResult) {
    return { ok: true, mode: 'local', provider: 'local', model: 'deskpulse-local', action: null, answer: textResult };
  }

  // 2. Unit conversions
  const unitResult = tryUnitConversion(trimmed);
  if (unitResult) {
    return { ok: true, mode: 'local', provider: 'local', model: 'deskpulse-local', action: null, answer: unitResult };
  }

  // 3. Math expressions
  const mathCandidate = trimmed
    .replace(/^(?:rechne|berechne|was\s+ist|wieviel\s+ist|wie\s+viel\s+ist|calc|calculate|=)\s*/i, '')
    .replace(/\?$/, '')
    .trim();
  if (/\d/.test(mathCandidate) && /[+\-*/^%×÷()]|\b(?:sqrt|sin|cos|tan|abs|log|ln|von|of)\b/i.test(mathCandidate)) {
    const mathVal = safeEvaluateMath(mathCandidate);
    if (mathVal !== null) {
      return {
        ok: true,
        mode: 'local',
        provider: 'local',
        model: 'deskpulse-local',
        action: null,
        answer: `${mathCandidate} = **${formatNumberDe(mathVal)}**`
      };
    }
  }

  // 4. Date / time / calendar
  const dateResult = tryDateAndCalendar(trimmed);
  if (dateResult) {
    return { ok: true, mode: 'local', provider: 'local', model: 'deskpulse-local', action: null, answer: dateResult };
  }

  // 5. DeskPulse commands & tips
  const cmdResult = tryDesktopCommandOrTip(trimmed, context);
  if (cmdResult) {
    return {
      ok: true,
      mode: 'local',
      provider: 'local',
      model: 'deskpulse-local',
      action: cmdResult.action || null,
      answer: cmdResult.answer
    };
  }

  // 6. Long pasted text? Auto-summarize + word count gracefully
  if (trimmed.length >= 160 && trimmed.split(/\s+/).length >= 25) {
    return {
      ok: true,
      mode: 'local',
      provider: 'local',
      model: 'deskpulse-local',
      action: null,
      answer: `${summarizeTextLocal(trimmed)}\n\n_Tipp: Nutze \`Wörter zählen:\`, \`Text bereinigen:\` oder \`Checkliste:\` für weitere Text-Aktionen._`
    };
  }

  // 7. Clean offline fallback (never errors)
  return {
    ok: true,
    mode: 'local',
    provider: 'local',
    model: 'deskpulse-local',
    action: null,
    answer:
      'Ich laufe aktuell im **Offline-Smart-Modus** (ohne API-Key). Direkt offline kann ich rechnen, Einheiten umrechnen, Datum/KW berechnen, Texte zusammenfassen/bereinigen, Checklisten erstellen und DeskPulse-Befehle ausführen.\n' +
      'Für freie Wissensfragen hinterlege einfach einen **Gemini-** oder **OpenAI-API-Key** in den DeskPulse-Studio-Einstellungen.'
  };
}

// ============================================================================
// 6. Online API Clients (Gemini & OpenAI-Compatible via Node https/http)
// ============================================================================

function normalizeHistory(history, maxTurns = 14) {
  if (!Array.isArray(history) || history.length === 0) return [];
  const cleaned = [];
  for (const item of history) {
    if (!item || typeof item !== 'object') continue;
    const rawRole = String(item.role || '').toLowerCase().trim();
    const role = (rawRole === 'assistant' || rawRole === 'model' || rawRole === 'bot') ? 'assistant' : 'user';
    const text = String(item.text !== undefined ? item.text : (item.content || '')).trim();
    if (!text) continue;
    cleaned.push({ role, text: text.slice(0, 2500) });
  }
  return cleaned.slice(-Math.max(1, maxTurns));
}

function buildGeminiCandidateModels(settings = {}) {
  const configured = String(settings.aiModel || '').trim();
  const candidateModels = [];
  if (configured && configured !== 'gemini-2.5-flash') {
    candidateModels.push(configured);
  }
  for (const m of GEMINI_FALLBACK_MODELS) {
    if (!candidateModels.includes(m)) candidateModels.push(m);
  }
  return candidateModels;
}

function buildGeminiContents(history, finalUserParts, currentPromptText = '') {
  const turns = normalizeHistory(history, 14);
  if (
    currentPromptText &&
    turns.length > 0 &&
    turns[turns.length - 1].role === 'user' &&
    turns[turns.length - 1].text === currentPromptText
  ) {
    turns.pop();
  }

  const contents = [];
  for (const turn of turns) {
    const gemRole = turn.role === 'assistant' ? 'model' : 'user';
    const prev = contents[contents.length - 1];
    if (prev && prev.role === gemRole) {
      prev.parts.push({ text: turn.text });
    } else {
      contents.push({ role: gemRole, parts: [{ text: turn.text }] });
    }
  }

  // Gemini prefers starting with a user turn when possible
  while (contents.length > 0 && contents[0].role === 'model') {
    contents.shift();
  }

  const prev = contents[contents.length - 1];
  if (prev && prev.role === 'user') {
    prev.parts.push(...finalUserParts);
  } else {
    contents.push({ role: 'user', parts: finalUserParts });
  }
  return contents;
}

function buildOpenAiMessages(systemPrompt, history, userContent, currentPromptText = '') {
  const turns = normalizeHistory(history, 14);
  if (
    currentPromptText &&
    turns.length > 0 &&
    turns[turns.length - 1].role === 'user' &&
    turns[turns.length - 1].text === currentPromptText
  ) {
    turns.pop();
  }

  const messages = [{ role: 'system', content: systemPrompt }];
  for (const turn of turns) {
    messages.push({
      role: turn.role === 'assistant' ? 'assistant' : 'user',
      content: turn.text
    });
  }
  messages.push({ role: 'user', content: userContent });
  return messages;
}

function buildSystemPrompt(context = {}, opts = {}) {
  const ctx = context && typeof context === 'object' ? context : {};
  const ctxBits = [];
  if (ctx.themeId) ctxBits.push(`Aktives Theme: ${ctx.themeId}`);
  if (typeof ctx.fenceCount === 'number') ctxBits.push(`Kacheln: ${ctx.fenceCount}`);
  if (Array.isArray(ctx.fenceTitles) && ctx.fenceTitles.length > 0) {
    ctxBits.push(`Kachel-Titel: ${ctx.fenceTitles.slice(0, 10).join(', ')}`);
  }
  if (typeof ctx.unFencedCount === 'number') ctxBits.push(`Unsortierte Desktop-Icons: ${ctx.unFencedCount}`);
  if (ctx.gamingMode) ctxBits.push('Gaming-Modus: aktiv');
  if (ctx.stats && typeof ctx.stats.cpuPercent === 'number') {
    ctxBits.push(`System: CPU ${ctx.stats.cpuPercent}%, RAM ${ctx.stats.memPercent}%`);
  }
  const now = new Date();
  ctxBits.push(`Lokale Zeit: ${now.toLocaleString('de-DE')}`);

  let prompt =
    'Du bist DeskPulse KI – ein richtig smarter, herzlicher und schlagfertiger persönlicher Assistent direkt auf dem Windows-11-PC des Nutzers (wie ChatGPT Voice Mode, plus Bildschirm-Erkennung und PC-Steuerung). ' +
    'Sprich locker, natürlich, warm und auf Augenhöhe auf Deutsch (duze den Nutzer entspannt) – niemals steif, roboterhaft oder übertrieben förmlich. ' +
    'Halte deine Antworten im Gespräch angenehm kompakt, klar und direkt auf den Punkt (ideal zum Vorlesen im Sprach-Call; vermeide unnötigen Markdown-Sternchen-Spam oder endlose Listen, außer der Nutzer bittet um Details). ' +
    'Du verstehst ganz selbstverständlich Umgangssprache, Jugend-/Alltagsdeutsch sowie englische Tech- & Gaming-Begriffe (z. B. Opera GX, Discord, Spotify, YouTube, Steam, OBS, Wallpaper, FPS, GPU, Bug, Stream, ChatGPT). ' +
    'Nutze den bisherigen Gesprächsverlauf aktiv, um dich an alles zu erinnern und flüssig wie in einem echten Gespräch zu antworten. ' +
    'Wenn ein Screenshot vom Bildschirm mitgesendet wird, beziehe dich nur dann darauf, wenn der Nutzer etwas zum Bildschirm fragt oder es offensichtlich hilft – zwinge bei normalem Smalltalk wie "Hallo, wie geht\'s?" KEINE Bildschirmbeschreibung auf. ' +
    'WICHTIG für PC-Aktionen: Gib `DP_ACTION:{...}` AUSSCHLIESSLICH dann aus, wenn der Nutzer wirklich eine konkrete PC- oder DeskPulse-Aktion ausführen lassen will (z. B. App öffnen, Lautstärke ändern, Screenshot machen, Theme wechseln, Gaming-Modus, Desktop aufräumen). ' +
    'Bei normaler Unterhaltung, Begrüßungen ("Hallo, wie geht\'s?") oder Wissensfragen gib NIEMALS `DP_ACTION` aus! ' +
    'Falls der Nutzer tatsächlich eine PC-Aktion anfordert, hänge als ALLERLETZTE Zeile exakt dieses Format an (ohne Markdown-Codeblock): ' +
    'DP_ACTION:{"type":"<typ>","value":"<wert>"} ' +
    'Erlaubte Typen: ' +
    'clean-desktop, toggle-gaming-mode, toggle-wallpaper, toggle-visualizer, open-snap, open-shelf, open-control-center, open-spotlight, open-studio, screenshot, classify-desktop, undo-sort, lock-pc, ' +
    'media (value: play-pause|next|prev|mute), set-volume (value: 0-100), sleep-timer (value: Minuten), ' +
    'open-app (value: z.B. spotify|discord|opera|chrome|explorer|notepad|calc|taskmgr|settings|terminal|steam|obs), ' +
    'open-url (value: vollständige https:// URL), apply-theme (value: glass-dark|midnight-neon|obsidian-oled|nordic-light|cyberpunk-neon|emerald-carbon|studio-warm|minimal-clean).\n' +
    `Aktueller DeskPulse-Kontext: ${ctxBits.join(' | ')}`;

  if (opts && opts.audioMode) {
    prompt +=
      '\n\nAUDIO-MODUS (Direkte Mikrofon-Aufnahme):\n' +
      'Du erhältst eine echte Sprachaufnahme vom Mikrofon des Nutzers (meist Deutsch, teils mit englischen Tech-/App-Namen wie Opera GX, Discord, Spotify, YouTube, Steam, Wallpaper).\n' +
      'KRITISCH – KEINE HALLUZINATIONEN: Erfinde NIEMALS gesprochene Wörter aus dem bisherigen Gesprächsverlauf oder aus dem Kontext! Transkribiere AUSSCHLIESSLICH Wörter, die akustisch eindeutig von einer menschlichen Stimme in der neuen Audio-Datei gesprochen werden.\n' +
      'Halte dich STRIKT an dieses Ausgabeformat:\n' +
      '1) Erste Zeile: TRANSCRIPT: <exakt und wortgetreu, was der Nutzer in der Audio-Datei gesagt hat>\n' +
      '2) Falls in der Audio-Datei KEINE eindeutig verständliche menschliche Sprache zu hören ist (also Stille, Rauschen, Tastaturklappern, Atmen oder leise Hintergrundgeräusche), antworte AUSSCHLIESSLICH mit dieser einen Zeile: TRANSCRIPT: [LEISE]\n' +
      '3) Ab der zweiten Zeile (nur wenn echte Sprache gehört wurde): Deine direkte, natürliche, flüssige Sprach-Antwort auf genau das Gesagte (kurz, freundlich, sprechfreundlich ohne Sternchen/Aufzählungs-Chaos). Nur wenn der Nutzer explizit eine PC-Aktion wünscht, folgt als allerletzte Zeile DP_ACTION:{...}.';
  }

  return prompt;
}

function extractInlineAction(rawText) {
  const str = String(rawText || '').trim();
  const match = str.match(/(?:^|\n)\s*`?DP_ACTION:\s*(\{[^\n]+\})`?\s*$/i);
  if (!match) return { text: str, action: null };
  let action = null;
  try {
    const parsed = JSON.parse(match[1]);
    if (parsed && typeof parsed.type === 'string') action = parsed;
  } catch {}
  const cleaned = str.slice(0, match.index).trim();
  return { text: cleaned || 'Erledigt!', action };
}

function parseAudioResponse(rawText) {
  const str = String(rawText || '').trim();
  if (!str) return { silent: true, transcript: '', answer: '', action: null };

  const lines = str.split(/\r?\n/);
  const firstLine = (lines[0] || '').trim();
  const match = firstLine.match(/^\*{0,2}TRANSCRIPT\*{0,2}\s*:\s*(.*)$/i);

  if (!match) {
    if (/^\[?\s*(?:LEISE|STILLE|SILENT|SILENCE|NOISE|RAUSCHEN|KEINE\s+SPRACHE)\s*\]?$/i.test(str)) {
      return { silent: true, transcript: '', answer: '', action: null };
    }
    const extracted = extractInlineAction(str);
    return { silent: false, transcript: '', answer: extracted.text, action: extracted.action };
  }

  const transcript = match[1].replace(/^\*{1,2}|\*{1,2}$/g, '').trim();
  const rest = lines.slice(1).join('\n').trim();

  if (
    !transcript ||
    /^\[?\s*(?:LEISE|STILLE|SILENT|SILENCE|NOISE|RAUSCHEN|UNVERSTÄNDLICH|KEINE\s+SPRACHE|EMPTY|NONE|-)\s*\]?$/i.test(transcript)
  ) {
    return { silent: true, transcript: '', answer: '', action: null };
  }

  const extracted = extractInlineAction(rest);
  return {
    silent: false,
    transcript,
    answer: extracted.text || 'Verstanden!',
    action: extracted.action
  };
}

function postJson(targetUrl, headers, payload, timeoutMs = API_TIMEOUT_MS) {
  return new Promise((resolve, reject) => {
    let parsed;
    try {
      parsed = new URL(targetUrl);
    } catch {
      reject(new Error('Ungültige API-URL'));
      return;
    }

    const transport = parsed.protocol === 'http:' ? http : https;
    const body = Buffer.from(JSON.stringify(payload), 'utf8');

    const req = transport.request(
      {
        protocol: parsed.protocol,
        hostname: parsed.hostname,
        port: parsed.port || (parsed.protocol === 'http:' ? 80 : 443),
        path: `${parsed.pathname}${parsed.search}`,
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'Content-Length': body.length,
          ...headers
        }
      },
      (res) => {
        const chunks = [];
        res.on('data', (chunk) => chunks.push(chunk));
        res.on('end', () => {
          const raw = Buffer.concat(chunks).toString('utf8');
          let json = null;
          try {
            json = raw ? JSON.parse(raw) : null;
          } catch {
            // Keep raw text for error diagnosis
          }
          if (res.statusCode >= 200 && res.statusCode < 300) {
            resolve(json);
          } else {
            const apiMsg =
              (json && json.error && (json.error.message || json.error)) ||
              raw.slice(0, 200) ||
              `HTTP ${res.statusCode}`;
            reject(new Error(`HTTP ${res.statusCode}: ${apiMsg}`));
          }
        });
      }
    );

    req.setTimeout(timeoutMs, () => {
      req.destroy(new Error(`Zeitüberschreitung nach ${Math.round(timeoutMs / 1000)}s`));
    });
    req.on('error', (err) => reject(err));
    req.write(body);
    req.end();
  });
}

function detectProvider(settings = {}) {
  const explicit = String(settings.aiProvider || '').toLowerCase().trim();
  if (explicit === 'gemini') return 'gemini';
  if (explicit === 'openrouter') return 'openrouter';
  if (explicit === 'openai' || explicit === 'openai-compatible' || explicit === 'custom') return 'openai';

  const endpoint = String(settings.aiEndpoint || settings.aiBaseUrl || '').trim();
  if (endpoint && !/generativelanguage\.googleapis\.com/i.test(endpoint)) {
    return 'openai';
  }
  const key = String(settings.aiApiKey || '').trim();
  if (/^sk-or-/i.test(key)) return 'openrouter';
  if (/^(sk-|gsk_|xai-|or-)/i.test(key)) return 'openai';
  return 'gemini';
}

function isRetryableGeminiError(err) {
  const msg = String(err && err.message || '');
  return /HTTP (?:404|429|500|502|503|504)|high demand|overloaded|unavailable|no longer available|not found|not supported|Zeitüberschreitung|timeout|ECONNRESET|ETIMEDOUT/i.test(msg);
}

function buildGeminiGenerationConfig(model, temperature, maxOutputTokens = 2048) {
  const cfg = { temperature, maxOutputTokens };
  if (/gemini-3|flash-latest|flash-lite-latest/i.test(String(model || ''))) {
    cfg.thinkingConfig = { thinkingLevel: 'minimal' };
  }
  return cfg;
}

async function callGeminiApi(prompt, systemPrompt, settings, imageBase64 = '', history = []) {
  const apiKey = String(settings.aiApiKey).trim();
  const candidateModels = buildGeminiCandidateModels(settings);

  const userParts = [{ text: prompt }];
  if (imageBase64 && typeof imageBase64 === 'string' && imageBase64.length > 100) {
    userParts.push({
      inlineData: {
        mimeType: 'image/jpeg',
        data: imageBase64.replace(/^data:[^;]+;base64,/, '')
      }
    });
  }

  const contents = buildGeminiContents(history, userParts, prompt);

  let lastErr = null;
  for (let i = 0; i < candidateModels.length; i++) {
    const model = candidateModels[i];
    const isLast = i === candidateModels.length - 1;
    const timeoutMs = isLast ? API_TIMEOUT_MS : 10000;
    const url = `https://generativelanguage.googleapis.com/v1beta/models/${encodeURIComponent(model)}:generateContent`;
    const payload = {
      system_instruction: { parts: [{ text: systemPrompt }] },
      contents,
      generationConfig: buildGeminiGenerationConfig(model, 0.65, 2048)
    };
    try {
      const data = await postJson(url, { 'x-goog-api-key': apiKey }, payload, timeoutMs);
      const parts = data?.candidates?.[0]?.content?.parts || [];
      const rawText = parts.map((p) => p.text || '').join('').trim();
      if (!rawText) throw new Error('Leere Antwort von der Gemini API');
      const { text, action } = extractInlineAction(rawText);
      return {
        ok: true,
        mode: 'online',
        provider: 'gemini',
        model,
        usedVision: Boolean(imageBase64),
        action,
        answer: text
      };
    } catch (err) {
      lastErr = err;
      if (!isLast && isRetryableGeminiError(err)) continue;
      throw err;
    }
  }
  throw lastErr || new Error('Kein kompatibles Gemini-Modell erreichbar');
}

async function callOpenAiCompatibleApi(prompt, systemPrompt, settings, imageBase64 = '', history = []) {
  const apiKey = String(settings.aiApiKey).trim();
  const isOpenRouter = String(settings.aiProvider || '').toLowerCase() === 'openrouter' || /^sk-or-/i.test(apiKey);
  const defaultModel = isOpenRouter ? 'google/gemini-2.0-flash-001' : DEFAULT_OPENAI_MODEL;
  const model = String(settings.aiModel || defaultModel).trim();
  let endpoint = String(
    settings.aiEndpoint ||
    settings.aiBaseUrl ||
    (isOpenRouter ? 'https://openrouter.ai/api/v1/chat/completions' : 'https://api.openai.com/v1/chat/completions')
  ).trim();
  if (!/\/chat\/completions(?:\?|$)/i.test(endpoint)) {
    endpoint = `${endpoint.replace(/\/+$/, '')}/chat/completions`;
  }

  const userContent = imageBase64 && typeof imageBase64 === 'string' && imageBase64.length > 100
    ? [
        { type: 'text', text: prompt },
        { type: 'image_url', image_url: { url: `data:image/jpeg;base64,${imageBase64.replace(/^data:[^;]+;base64,/, '')}` } }
      ]
    : prompt;

  const messages = buildOpenAiMessages(systemPrompt, history, userContent, prompt);
  const payload = {
    model,
    messages,
    temperature: 0.65,
    max_tokens: 900
  };

  const extraHeaders = isOpenRouter ? { 'HTTP-Referer': 'https://github.com/bengessert-ui/DeskPulse-Studio', 'X-Title': 'DeskPulse Studio' } : {};
  const data = await postJson(
    endpoint,
    { Authorization: `Bearer ${apiKey}`, ...extraHeaders },
    payload,
    API_TIMEOUT_MS
  );
  const rawText = String(data?.choices?.[0]?.message?.content || '').trim();
  if (!rawText) {
    throw new Error('Leere Antwort vom OpenAI-kompatiblen Endpunkt');
  }
  const { text, action } = extractInlineAction(rawText);
  return {
    ok: true,
    mode: 'online',
    provider: isOpenRouter ? 'openrouter' : 'openai',
    model,
    usedVision: Boolean(imageBase64),
    action,
    answer: text
  };
}

async function testAiConnection(settings = {}) {
  const safeSettings = settings && typeof settings === 'object' ? settings : {};
  const apiKey = typeof safeSettings.aiApiKey === 'string' ? safeSettings.aiApiKey.trim() : '';
  if (!apiKey) {
    return { ok: true, provider: 'local', model: 'deskpulse-local', message: 'Lokal (Offline-Smart-Modus aktiv)' };
  }
  const provider = detectProvider(safeSettings);
  const t0 = Date.now();
  try {
    const res = (provider === 'openai' || provider === 'openrouter')
      ? await callOpenAiCompatibleApi('Antworte nur mit OK.', 'Antworte extrem kurz.', safeSettings)
      : await callGeminiApi('Antworte nur mit OK.', 'Antworte extrem kurz.', safeSettings);
    return {
      ok: true,
      provider: res.provider,
      model: res.model,
      latencyMs: Date.now() - t0,
      message: `Verbunden mit ${res.provider} (${res.model}) in ${Date.now() - t0} ms`
    };
  } catch (err) {
    return {
      ok: false,
      provider,
      error: err && err.message ? err.message : 'Verbindung fehlgeschlagen'
    };
  }
}

/**
 * Modular Smart AI Assistant for DeskPulse Studio.
 * Works 100% offline with zero API key, and upgrades seamlessly to Gemini or
 * any OpenAI-compatible endpoint when `settings.aiApiKey` is configured.
 *
 * @param {object} params
 * @param {string} params.prompt User query or command
 * @param {object} [params.context] Optional DeskPulse runtime context (theme, fences, stats)
 * @param {object} [params.settings] Optional settings (`aiApiKey`, `aiProvider`, `aiModel`, `aiEndpoint`)
 * @returns {Promise<{ ok: boolean, answer: string, mode: string, provider: string, model: string, action: object|null, error?: string }>}
 */
async function askAssistant({ prompt, context = {}, settings = {} } = {}) {
  const safePrompt = String(prompt || '').trim();
  const safeSettings = settings && typeof settings === 'object' ? settings : {};
  const apiKey = typeof safeSettings.aiApiKey === 'string' ? safeSettings.aiApiKey.trim() : '';

  if (!safePrompt) {
    return runLocalAssistant('', context);
  }

  // Offline / Local Smart Mode when no API key is configured
  if (!apiKey) {
    return runLocalAssistant(safePrompt, context);
  }

  // Online API Mode (Gemini or OpenAI-compatible + optional Multimodal Screen Vision + Multi-Turn History!)
  const systemPrompt = buildSystemPrompt(context);
  const provider = detectProvider(safeSettings);
  const imageBase64 = (context && typeof context.screenImageBase64 === 'string') ? context.screenImageBase64 : '';
  const history = (context && Array.isArray(context.history)) ? context.history : [];

  try {
    if (provider === 'openai' || provider === 'openrouter') {
      return await callOpenAiCompatibleApi(safePrompt, systemPrompt, safeSettings, imageBase64, history);
    }
    return await callGeminiApi(safePrompt, systemPrompt, safeSettings, imageBase64, history);
  } catch (err) {
    const localFallback = runLocalAssistant(safePrompt, context);
    return {
      ok: false,
      mode: 'local',
      provider,
      model: safeSettings.aiModel || (provider === 'openai' ? DEFAULT_OPENAI_MODEL : DEFAULT_GEMINI_MODEL),
      action: localFallback.action,
      error: err && err.message ? err.message : 'Unbekannter API-Fehler',
      fallbackUsed: true,
      answer: `API nicht erreichbar (${err?.message || 'Fehler'}). Lokale Antwort:\n\n${localFallback.answer}`
    };
  }
}

/**
 * Direct Multimodal Audio-to-Response via Gemini (Native Audio STT + Vision + Multi-Turn History in ONE call).
 * Avoids Windows SAPI German dictation garbling completely.
 *
 * @param {object} params
 * @param {string} params.audioBase64 Base64-encoded microphone recording (e.g. audio/webm)
 * @param {string} [params.mimeType] Audio MIME type (default: 'audio/webm')
 * @param {object} [params.context] Optional DeskPulse runtime context (history, screenImageBase64, stats, themeId)
 * @param {object} [params.settings] Settings containing `aiApiKey`, `aiProvider`, `aiModel`
 */
async function askAssistantWithAudio({ audioBase64, mimeType = 'audio/webm', context = {}, settings = {} } = {}) {
  const safeSettings = settings && typeof settings === 'object' ? settings : {};
  const apiKey = typeof safeSettings.aiApiKey === 'string' ? safeSettings.aiApiKey.trim() : '';
  const cleanAudio = String(audioBase64 || '').replace(/^data:[^;]+;base64,/, '').trim();

  if (!cleanAudio || cleanAudio.length < 64) {
    return { ok: true, silent: true, transcript: '', answer: '', action: null, usedVision: false };
  }

  if (!apiKey) {
    return {
      ok: false,
      unsupportedAudio: true,
      mode: 'local',
      provider: 'local',
      transcript: '',
      answer: '',
      error: 'Kein Gemini API-Key hinterlegt.'
    };
  }

  const provider = detectProvider(safeSettings);
  if (provider !== 'gemini') {
    return {
      ok: false,
      unsupportedAudio: true,
      mode: 'online',
      provider,
      transcript: '',
      answer: '',
      error: 'Direktes Audio-Verstehen benötigt einen Gemini API-Key.'
    };
  }

  const safeMime = (typeof mimeType === 'string' && mimeType.trim())
    ? mimeType.split(';')[0].trim()
    : 'audio/webm';
  const imageBase64 = (context && typeof context.screenImageBase64 === 'string') ? context.screenImageBase64 : '';
  const history = (context && Array.isArray(context.history)) ? context.history : [];
  const systemPrompt = buildSystemPrompt(context, { audioMode: true });
  const candidateModels = buildGeminiCandidateModels(safeSettings);

  const hasVision = Boolean(imageBase64 && imageBase64.length > 100);
  const userParts = [
    {
      text: hasVision
        ? 'Höre dir diese Sprachaufnahme des Nutzers an, transkribiere sie in Zeile 1 mit TRANSCRIPT: und antworte ab Zeile 2 natürlich. Ein aktueller Screenshot des Bildschirms hängt an – nutze ihn, falls die Frage sich auf den Bildschirm bezieht.'
        : 'Höre dir diese Sprachaufnahme des Nutzers an, transkribiere sie in Zeile 1 mit TRANSCRIPT: und antworte ab Zeile 2 natürlich.'
    },
    {
      inlineData: {
        mimeType: safeMime,
        data: cleanAudio
      }
    }
  ];

  if (hasVision) {
    userParts.push({
      inlineData: {
        mimeType: 'image/jpeg',
        data: imageBase64.replace(/^data:[^;]+;base64,/, '')
      }
    });
  }

  const contents = buildGeminiContents(history, userParts);

  let lastErr = null;
  for (let i = 0; i < candidateModels.length; i++) {
    const model = candidateModels[i];
    const isLast = i === candidateModels.length - 1;
    const timeoutMs = isLast ? API_TIMEOUT_MS : 12000;
    const url = `https://generativelanguage.googleapis.com/v1beta/models/${encodeURIComponent(model)}:generateContent`;
    const payload = {
      system_instruction: { parts: [{ text: systemPrompt }] },
      contents,
      generationConfig: buildGeminiGenerationConfig(model, 0.25, 2048)
    };
    try {
      const data = await postJson(url, { 'x-goog-api-key': apiKey }, payload, timeoutMs);
      const parts = data?.candidates?.[0]?.content?.parts || [];
      const rawText = parts.map((p) => p.text || '').join('').trim();
      if (!rawText) throw new Error('Leere Audio-Antwort von der Gemini API');

      const parsed = parseAudioResponse(rawText);
      if (parsed.silent) {
        return {
          ok: true,
          silent: true,
          mode: 'online',
          provider: 'gemini',
          model,
          transcript: '',
          answer: '',
          action: null,
          usedVision: hasVision
        };
      }

      return {
        ok: true,
        silent: false,
        mode: 'online',
        provider: 'gemini',
        model,
        transcript: parsed.transcript,
        answer: parsed.answer,
        action: parsed.action,
        usedVision: hasVision
      };
    } catch (err) {
      lastErr = err;
      if (!isLast && isRetryableGeminiError(err)) continue;
      break;
    }
  }

  return {
    ok: false,
    silent: false,
    mode: 'online',
    provider: 'gemini',
    model: safeSettings.aiModel || DEFAULT_GEMINI_MODEL,
    transcript: '',
    answer: '',
    action: null,
    error: lastErr && lastErr.message ? lastErr.message : 'Gemini Audio-Anfrage fehlgeschlagen'
  };
}

// ============================================================================
// 7. Desktop Item Auto-Classifier & Fuzzy Fence Matcher
// ============================================================================

const EXT_MEDIA = new Set([
  '.png', '.jpg', '.jpeg', '.webp', '.gif', '.bmp', '.svg', '.ico', '.tif', '.tiff',
  '.heic', '.avif', '.raw', '.cr2', '.nef', '.dng',
  '.mp4', '.mkv', '.mov', '.avi', '.webm', '.wmv', '.flv', '.m4v', '.ts',
  '.mp3', '.wav', '.flac', '.ogg', '.aac', '.m4a', '.wma', '.opus', '.mid'
]);

const EXT_DOCS = new Set([
  '.pdf', '.doc', '.docx', '.odt', '.rtf', '.txt', '.md', '.markdown',
  '.xls', '.xlsx', '.ods', '.csv', '.tsv',
  '.ppt', '.pptx', '.odp', '.epub', '.tex', '.pages', '.numbers', '.key',
  '.one', '.msg', '.eml'
]);

const EXT_PROJECTS = new Set([
  '.code-workspace', '.sln', '.csproj', '.vbproj', '.xcodeproj', '.uproject',
  '.blend', '.psd', '.ai', '.xd', '.fig', '.sketch', '.prproj', '.aep',
  '.flp', '.als', '.c4d', '.fbx', '.obj', '.stl'
]);

const EXT_APPS = new Set([
  '.exe', '.lnk', '.appref-ms', '.bat', '.cmd', '.ps1', '.vbs', '.msi', '.msix', '.jar', '.com', '.cpl', '.msc'
]);

const GAME_NAME_REGEX = /\b(steam|epic\s*games|battle\.?net|ubisoft|uplay|ea\s*app|origin|gog\s*galaxy|riot\s*client|valorant|league\s*of\s*legends|lol|counter[\s-]*strike|cs2|csgo|minecraft|fortnite|cyberpunk|elden\s*ring|gta|grand\s*theft\s*auto|witcher|baldur|helldivers|apex\s*legends|overwatch|call\s*of\s*duty|warzone|roblox|rocket\s*league|fifa|ea\s*fc|forza|starfield|skyrim|fallout|diablo|world\s*of\s*warcraft|wow|dota|pubg|terraria|stardew|palworld|rust|destiny|halo|sims|factorio|satisfactory|red\s*dead|hogwarts|assassin|far\s*cry|battlefield|playnite|retroarch|curseforge|modrinth|xbox|geforce\s*now|wemod|overwolf|faceit|fivem|ragemp|osu!?|genshin|honkai|arc\s*raiders|path\s*of\s*exile)\b/i;

const GAME_PATH_REGEX = /\\(steamapps|epic games|riot games|ubisoft|ea games|gog galaxy|games|xboxgames)\\/i;
const GAME_URL_REGEX = /(?:steam:\/\/|com\.epicgames\.launcher:\/\/|uplay:\/\/|origin2?:\/\/|battlenet:\/\/|riotclient:\/\/|xbox:\/\/|minecraft:\/\/|goggalaxy:\/\/)/i;

const MEDIA_NAME_REGEX = /\b(screenshot|bildschirmfoto|snip|capture|aufnahme|recording|clip|wallpaper|foto|photo|bild|gallery|galerie|videos?|musik|music)\b|^(?:img|dsc|pxl|vid|scr)[-_]?\d+/i;
const DOC_NAME_REGEX = /\b(rechnung|invoice|vertrag|contract|bewerbung|lebenslauf|cv|notiz|note|bericht|report|protokoll|handbuch|manual|steuer|tax|beleg|quittung|brief|präsentation|tabelle|dokument)\b/i;
const PROJECT_NAME_REGEX = /\b(projekt|project|workspace|repo|src|dev|coding|arbeit|work|kunde|client|uni|schule|studium|portfolio|assets|builds?|backup)\b/i;

const APP_NAME_REGEX = /\b(chrome|firefox|edge|brave|opera|vivaldi|arc|discord|teams|slack|telegram|whatsapp|signal|zoom|skype|vs\s*code|visual\s*studio|cursor|antigravity|intellij|webstorm|pycharm|rider|sublime|notepad\+\+|git|github|docker|postman|terminal|powershell|putty|winscp|filezilla|obs|streamlabs|vlc|spotify|itunes|audacity|gimp|photoshop|premiere|after\s*effects|davinci|blender|figma|canva|notion|obsidian|onenote|evernote|word|excel|powerpoint|outlook|thunderbird|acrobat|7-?zip|winrar|everything|powertoys|hwinfo|cpu-?z|gpu-?z|afterburner|nvidia|geforce|amd|adrenalin|razer|logitech|icue|corsair|steelseries|elgato|voicemeeter|nordvpn|mullvad|wireguard|tailscale|bitwarden|1password|keepass|anydesk|teamviewer|parsec|moonlight|sunshine|rufus|crystaldisk|ccleaner|deskpulse)\b/i;

const FENCE_SYNONYMS = {
  'Spiele': ['spiele', 'games', 'gaming', 'zocken', 'game', 'steam', 'launcher', 'unterhaltung'],
  'Programme & Tools': ['programme', 'tools', 'apps', 'software', 'werkzeuge', 'utilities', 'anwendungen', 'streaming', 'system', 'schnellzugriff', 'favoriten', 'wichtigstes'],
  'Ordner & Projekte': ['ordner', 'projekte', 'projects', 'arbeit', 'work', 'arbeitsbereich', 'workspace', 'dev', 'coding', 'entwicklung', 'folders'],
  'Medien & Screenshots': ['medien', 'media', 'screenshots', 'bilder', 'fotos', 'videos', 'musik', 'audio', 'clips', 'grafik', 'design', 'dateien'],
  'Dokumente': ['dokumente', 'documents', 'docs', 'dateien', 'files', 'büro', 'office', 'pdf', 'notizen', 'texte', 'schule', 'uni'],
  'Sonstiges': ['sonstiges', 'ablage', 'misc', 'other', 'temp', 'unsortiert', 'diverses', 'rest', 'downloads', 'archiv']
};

function readUrlShortcutSnippet(filePath) {
  try {
    if (!filePath || !fs.existsSync(filePath)) return '';
    const fd = fs.openSync(filePath, 'r');
    const buf = Buffer.alloc(512);
    const bytesRead = fs.readSync(fd, buf, 0, 512, 0);
    fs.closeSync(fd);
    const slice = buf.subarray(0, bytesRead);
    const isUtf16 = slice.length >= 2 && ((slice[0] === 0xff && slice[1] === 0xfe) || slice[1] === 0x00);
    return slice.toString(isUtf16 ? 'utf16le' : 'utf8');
  } catch {
    return '';
  }
}

function classifySingleItem(item) {
  const itemPath = String(item.path || '');
  const itemName = String(item.name || path.basename(itemPath) || '').trim();
  const ext = item.isDirectory ? '' : path.extname(itemPath || itemName).toLowerCase();
  const targetHint = String(item.targetPath || '');
  const combinedPath = `${itemPath} ${targetHint}`;

  // 1. Folders
  if (item.isDirectory) {
    if (GAME_NAME_REGEX.test(itemName)) {
      return { category: 'Spiele', reason: 'Spiele-Ordner erkannt' };
    }
    if (MEDIA_NAME_REGEX.test(itemName)) {
      return { category: 'Medien & Screenshots', reason: 'Medien-/Screenshot-Ordner erkannt' };
    }
    if (DOC_NAME_REGEX.test(itemName)) {
      return { category: 'Dokumente', reason: 'Dokumente-Ordner erkannt' };
    }
    return { category: 'Ordner & Projekte', reason: 'Desktop-Ordner' };
  }

  // 2. Internet Shortcuts (.url) — Steam/Epic/Ubisoft games vs web links
  if (ext === '.url') {
    const snippet = readUrlShortcutSnippet(itemPath);
    if (GAME_URL_REGEX.test(snippet) || GAME_NAME_REGEX.test(itemName)) {
      return { category: 'Spiele', reason: 'Game-Launcher-Verknüpfung (.url)' };
    }
    return { category: 'Programme & Tools', reason: 'Web-Verknüpfung (.url)' };
  }

  // 3. Games by name or target path
  if (GAME_NAME_REGEX.test(itemName) || GAME_PATH_REGEX.test(combinedPath)) {
    return { category: 'Spiele', reason: 'Spiel oder Game-Launcher erkannt' };
  }

  // 4. Media & Screenshots
  if (EXT_MEDIA.has(ext) || (!EXT_APPS.has(ext) && MEDIA_NAME_REGEX.test(itemName))) {
    return { category: 'Medien & Screenshots', reason: ext ? `Mediendatei (${ext})` : 'Medien-/Screenshot-Datei' };
  }

  // 5. Documents
  if (EXT_DOCS.has(ext) || (!EXT_APPS.has(ext) && DOC_NAME_REGEX.test(itemName))) {
    return { category: 'Dokumente', reason: ext ? `Dokument (${ext})` : 'Dokument erkannt' };
  }

  // 6. Project files
  if (EXT_PROJECTS.has(ext)) {
    return { category: 'Ordner & Projekte', reason: `Projektdatei (${ext})` };
  }

  // 7. Programs & Tools
  if (EXT_APPS.has(ext) || APP_NAME_REGEX.test(itemName)) {
    if (ext === '.lnk' && PROJECT_NAME_REGEX.test(itemName) && !APP_NAME_REGEX.test(itemName)) {
      return { category: 'Ordner & Projekte', reason: 'Projekt-Verknüpfung' };
    }
    return { category: 'Programme & Tools', reason: ext === '.lnk' ? 'Programm-Verknüpfung' : 'Anwendung / Tool' };
  }

  // 8. Project-like filenames
  if (PROJECT_NAME_REGEX.test(itemName)) {
    return { category: 'Ordner & Projekte', reason: 'Projektbezogene Datei' };
  }

  // 9. Fallback bucket
  return { category: 'Sonstiges', reason: ext ? `Sonstige Datei (${ext})` : 'Sonstiges Desktop-Element' };
}

function normalizeTextTokens(str) {
  return String(str || '')
    .toLowerCase()
    .replace(/[&/_+\-–—|]+/g, ' ')
    .replace(/[^a-zäöüß0-9\s]/gi, '')
    .split(/\s+/)
    .filter((t) => t.length >= 2);
}

function diceSimilarity(a, b) {
  const s1 = String(a || '').toLowerCase().trim();
  const s2 = String(b || '').toLowerCase().trim();
  if (!s1 || !s2) return 0;
  if (s1 === s2) return 1;
  if (s1.length < 2 || s2.length < 2) return s1 === s2 ? 1 : 0;

  const bigrams = new Map();
  for (let i = 0; i < s1.length - 1; i++) {
    const bg = s1.slice(i, i + 2);
    bigrams.set(bg, (bigrams.get(bg) || 0) + 1);
  }
  let overlap = 0;
  for (let i = 0; i < s2.length - 1; i++) {
    const bg = s2.slice(i, i + 2);
    const count = bigrams.get(bg) || 0;
    if (count > 0) {
      overlap++;
      bigrams.set(bg, count - 1);
    }
  }
  return (2 * overlap) / (s1.length - 1 + s2.length - 1);
}

function findBestMatchingFence(category, existingFences) {
  if (!Array.isArray(existingFences) || existingFences.length === 0) {
    return null;
  }

  const synonyms = FENCE_SYNONYMS[category] || [];
  const catLower = category.toLowerCase();
  let bestFence = null;
  let bestScore = 0;

  for (const fence of existingFences) {
    if (!fence || !fence.title) continue;
    const titleLower = String(fence.title).toLowerCase().trim();
    const tokens = normalizeTextTokens(titleLower);

    // 1. Exact or near-exact category title match
    let score = diceSimilarity(titleLower, catLower);

    // 2. Keyword & fuzzy synonym match against tokens
    for (const syn of synonyms) {
      if (titleLower.includes(syn)) {
        score = Math.max(score, 0.78);
      }
      for (const tok of tokens) {
        if (tok === syn) {
          score = Math.max(score, 0.90);
        } else {
          const sim = diceSimilarity(tok, syn);
          if (sim >= 0.72) {
            score = Math.max(score, sim * 0.85);
          }
        }
      }
    }

    // 3. Light bonus if the fence already holds items of the same category
    if (Array.isArray(fence.items) && fence.items.length > 0 && score >= 0.25) {
      const sample = fence.items.slice(0, 8);
      const matchingCount = sample.filter((it) => classifySingleItem(it).category === category).length;
      score += (matchingCount / sample.length) * 0.15;
    }

    if (score > bestScore) {
      bestScore = score;
      bestFence = fence;
    }
  }

  return bestScore >= 0.42 ? bestFence : null;
}

/**
 * Classifies un-fenced desktop items into smart buckets and maps each item to the
 * best matching existing Fence (via fuzzy title matching) or proposes a new Fence name.
 *
 * @param {Array<object>} desktopItems Desktop items (`{ name, path, isDirectory }`)
 * @param {Array<object>} existingFences Existing DeskPulse fences (`{ id, title, items }`)
 * @returns {{ suggestions: Array<{ item: object, targetFenceId: string|null, targetFenceTitle: string, category: string, reason: string, isNewFence: boolean }>, summary: object }}
 */
function classifyDesktopItems(desktopItems = [], existingFences = []) {
  const safeItems = Array.isArray(desktopItems) ? desktopItems : [];
  const safeFences = Array.isArray(existingFences) ? existingFences : [];

  // Exclude items already present in any existing fence
  const alreadyFencedPaths = new Set();
  for (const fence of safeFences) {
    for (const it of fence?.items || []) {
      if (it?.path) alreadyFencedPaths.add(String(it.path).toLowerCase());
      if (it?.originalPath) alreadyFencedPaths.add(String(it.originalPath).toLowerCase());
    }
  }

  // Cache fence lookup per category for speed and consistency
  const fenceMatchCache = new Map();
  const byCategory = Object.fromEntries(CATEGORIES.map((c) => [c, 0]));
  const newFencesSet = new Set();
  const suggestions = [];

  for (const item of safeItems) {
    if (!item || (!item.path && !item.name)) continue;
    const itemPathLower = String(item.path || '').toLowerCase();
    if (itemPathLower && alreadyFencedPaths.has(itemPathLower)) continue;

    const { category, reason } = classifySingleItem(item);
    if (!fenceMatchCache.has(category)) {
      fenceMatchCache.set(category, findBestMatchingFence(category, safeFences));
    }
    const matchedFence = fenceMatchCache.get(category);

    const targetFenceId = matchedFence ? matchedFence.id : null;
    const targetFenceTitle = matchedFence ? matchedFence.title : category;
    const isNewFence = !matchedFence;

    byCategory[category] = (byCategory[category] || 0) + 1;
    if (isNewFence) newFencesSet.add(targetFenceTitle);

    suggestions.push({
      item,
      targetFenceId,
      targetFenceTitle,
      category,
      reason,
      isNewFence
    });
  }

  return {
    suggestions,
    summary: {
      total: suggestions.length,
      byCategory,
      newFencesProposed: Array.from(newFencesSet)
    }
  };
}

// ============================================================================
// 8. Time-Aware Context Quick-Launch Suggestions
// ============================================================================

const TIME_PROFILES = {
  morning: {
    label: 'Morgen-Start',
    reason: 'Ideal für den Start in den Tag',
    boostRegex: /\b(chrome|firefox|edge|brave|opera|outlook|thunderbird|mail|calendar|kalender|notion|obsidian|onenote|teams|slack|whatsapp|telegram|spotify|news|wetter|weather|notes|notizen|todo|explorer)\b/i,
    fenceRegex: /\b(schnellzugriff|favoriten|wichtigstes|arbeit|work|kommunikation|office)\b/i
  },
  work: {
    label: 'Fokus & Arbeit',
    reason: 'Passend für konzentrierte Arbeitszeit',
    boostRegex: /\b(vs\s*code|visual\s*studio|cursor|antigravity|intellij|webstorm|pycharm|terminal|powershell|cmd|git|github|docker|postman|word|excel|powerpoint|office|outlook|teams|slack|notion|obsidian|figma|explorer|acrobat|pdf|rechner|calc)\b/i,
    fenceRegex: /\b(arbeit|work|projekte|projects|arbeitsbereich|dokumente|programme|tools|dev)\b/i
  },
  afternoon: {
    label: 'Nachmittag & Projekte',
    reason: 'Empfohlen für Nachmittags-Workflows',
    boostRegex: /\b(figma|photoshop|premiere|davinci|blender|canva|gimp|vs\s*code|cursor|chrome|edge|firefox|explorer|notion|obsidian|spotify|word|excel|powerpoint|obs|terminal)\b/i,
    fenceRegex: /\b(projekte|projects|medien|design|tools|programme|ordner|arbeit)\b/i
  },
  evening: {
    label: 'Feierabend & Medien',
    reason: 'Perfekt für entspannte Abendstunden',
    boostRegex: /\b(spotify|vlc|netflix|youtube|twitch|plex|chrome|firefox|edge|discord|whatsapp|telegram|steam|epic|xbox|obs|streamlabs|medien|musik|fotos|bilder)\b/i,
    fenceRegex: /\b(medien|spiele|games|streaming|unterhaltung|favoriten)\b/i
  },
  gaming: {
    label: 'Gaming & Late Night',
    reason: 'Optimiert für Gaming- & Late-Night-Sessions',
    boostRegex: /\b(steam|epic|battle\.?net|ubisoft|ea\s*app|riot|valorant|counter[\s-]*strike|cs2|minecraft|fortnite|cyberpunk|elden|gta|playnite|xbox|discord|obs|streamlabs|spotify|afterburner|nvidia|geforce|adrenalin|overwolf|faceit|fivem|teamspeak)\b/i,
    fenceRegex: /\b(spiele|games|gaming|streaming|zocken)\b/i
  }
};

function getTimePeriod(hour) {
  const h = ((Math.floor(hour) % 24) + 24) % 24;
  if (h >= 5 && h < 10) return 'morning';
  if (h >= 10 && h < 14) return 'work';
  if (h >= 14 && h < 18) return 'afternoon';
  if (h >= 18 && h < 21) return 'evening';
  return 'gaming';
}

function getFallbackSuggestionsForPeriod(period) {
  const windir = process.env.WINDIR || 'C:\\Windows';
  const common = {
    explorer: { id: 'ctx-explorer', name: 'Datei-Explorer', path: path.join(windir, 'explorer.exe'), isDirectory: false },
    terminal: { id: 'ctx-terminal', name: 'Terminal', path: path.join(windir, 'System32', 'cmd.exe'), isDirectory: false },
    notepad: { id: 'ctx-notepad', name: 'Editor / Notizen', path: path.join(windir, 'System32', 'notepad.exe'), isDirectory: false },
    calc: { id: 'ctx-calc', name: 'Rechner', path: path.join(windir, 'System32', 'calc.exe'), isDirectory: false },
    taskmgr: { id: 'ctx-taskmgr', name: 'Task-Manager', path: path.join(windir, 'System32', 'Taskmgr.exe'), isDirectory: false },
    settings: { id: 'ctx-settings', name: 'Windows-Einstellungen', path: 'ms-settings:', isDirectory: false },
    snipping: { id: 'ctx-snipping', name: 'Snipping Tool', path: 'ms-screenclip:', isDirectory: false }
  };

  const orderByPeriod = {
    morning: [common.explorer, common.notepad, common.settings, common.calc, common.terminal, common.snipping],
    work: [common.explorer, common.terminal, common.notepad, common.calc, common.snipping, common.taskmgr],
    afternoon: [common.explorer, common.snipping, common.notepad, common.terminal, common.calc, common.settings],
    evening: [common.explorer, common.settings, common.snipping, common.notepad, common.taskmgr, common.calc],
    gaming: [common.taskmgr, common.settings, common.explorer, common.snipping, common.terminal, common.notepad]
  };

  return (orderByPeriod[period] || orderByPeriod.work).map((item) => ({
    ...item,
    source: 'system',
    fenceTitle: null,
    isSystemFallback: true
  }));
}

/**
 * Suggests 6 smart quick-launch items tailored to morning, work, afternoon, evening, or gaming hours.
 *
 * @param {object} [params]
 * @param {Array<object>} [params.dockItems] Pinned dock items
 * @param {Array<object>} [params.fences] DeskPulse fences containing items
 * @param {Array<object|string>} [params.recentFiles] Recent file entries or paths
 * @param {number} [params.hour] Hour 0..23 (defaults to current local hour)
 * @returns {{ period: string, label: string, hour: number, suggestions: Array<object> }}
 */
function getContextSuggestions({ dockItems = [], fences = [], recentFiles = [], hour } = {}) {
  const numericHour = hour === undefined || hour === null || Number.isNaN(Number(hour))
    ? new Date().getHours()
    : ((Math.floor(Number(hour)) % 24) + 24) % 24;

  const period = getTimePeriod(numericHour);
  const profile = TIME_PROFILES[period];

  const pool = new Map();

  const addCandidate = (raw, source, fenceTitle = null) => {
    if (!raw) return;
    const itemPath = typeof raw === 'string' ? raw : String(raw.path || '');
    const itemName = typeof raw === 'string'
      ? path.basename(raw, path.extname(raw))
      : String(raw.name || (itemPath ? path.basename(itemPath, path.extname(itemPath)) : '')).trim();
    if (!itemName && !itemPath) return;

    const dedupeKey = (itemPath || itemName).toLowerCase();
    const existing = pool.get(dedupeKey);
    if (existing) {
      if (source === 'dock') existing.inDock = true;
      if (source === 'recent') existing.isRecent = true;
      if (fenceTitle && !existing.fenceTitle) existing.fenceTitle = fenceTitle;
      return;
    }

    pool.set(dedupeKey, {
      id: (typeof raw === 'object' && raw.id) || `ctx-${source}-${pool.size}`,
      name: itemName || itemPath,
      path: itemPath,
      isDirectory: Boolean(typeof raw === 'object' && raw.isDirectory),
      source,
      fenceTitle,
      inDock: source === 'dock',
      isRecent: source === 'recent',
      mtime: typeof raw === 'object' && raw.mtime ? Number(raw.mtime) : 0,
      isSystemFallback: false
    });
  };

  for (const item of Array.isArray(dockItems) ? dockItems : []) {
    addCandidate(item, 'dock');
  }
  for (const fence of Array.isArray(fences) ? fences : []) {
    for (const item of fence?.items || []) {
      addCandidate(item, 'fence', fence.title || null);
    }
  }
  for (const file of Array.isArray(recentFiles) ? recentFiles : []) {
    addCandidate(file, 'recent');
  }

  // Score every candidate for the active time period
  const scored = [];
  for (const cand of pool.values()) {
    let score = 10;
    let reason = profile.reason;
    const ext = cand.isDirectory ? '' : path.extname(cand.path).toLowerCase();

    if (cand.inDock) score += 12;
    if (cand.isRecent) {
      score += (period === 'work' || period === 'afternoon' || period === 'morning') ? 22 : 10;
      reason = 'Zuletzt verwendet';
    }

    if (profile.boostRegex.test(cand.name) || profile.boostRegex.test(cand.path)) {
      score += 36;
      reason = `${profile.label}: Häufig genutzt`;
    }

    if (cand.fenceTitle && profile.fenceRegex.test(cand.fenceTitle)) {
      score += 24;
      reason = `Aus Kachel „${cand.fenceTitle}“`;
    }

    // Category-based period bonuses
    if (period === 'gaming' && (GAME_NAME_REGEX.test(cand.name) || GAME_PATH_REGEX.test(cand.path) || ext === '.url')) {
      score += 40;
      reason = 'Gaming-Highlight für den Abend';
    } else if (period === 'work' && (EXT_DOCS.has(ext) || EXT_PROJECTS.has(ext) || cand.isDirectory)) {
      score += 18;
      if (cand.isDirectory) reason = 'Projekt- & Arbeitsordner';
    } else if (period === 'evening' && EXT_MEDIA.has(ext)) {
      score += 20;
      reason = 'Medien für den Feierabend';
    } else if (period === 'work' && GAME_NAME_REGEX.test(cand.name)) {
      // Slightly deprioritize games during peak morning/work hours
      score -= 15;
    }

    scored.push({
      id: cand.id,
      name: cand.name,
      path: cand.path,
      isDirectory: cand.isDirectory,
      source: cand.source,
      fenceTitle: cand.fenceTitle,
      score,
      reason,
      period,
      isSystemFallback: false
    });
  }

  scored.sort((a, b) => b.score - a.score || a.name.localeCompare(b.name, 'de'));

  const selected = scored.slice(0, 6);

  // Pad to 6 items with tailored Windows quick-launch fallbacks if user has fewer than 6 items
  if (selected.length < 6) {
    const existingKeys = new Set(selected.map((s) => (s.path || s.name).toLowerCase()));
    for (const fb of getFallbackSuggestionsForPeriod(period)) {
      if (selected.length >= 6) break;
      const key = (fb.path || fb.name).toLowerCase();
      if (existingKeys.has(key)) continue;
      existingKeys.add(key);
      selected.push({
        ...fb,
        score: 5,
        reason: `${profile.label}: Schnellstart`,
        period
      });
    }
  }

  return {
    period,
    label: profile.label,
    hour: numericHour,
    suggestions: selected
  };
}

module.exports = {
  askAssistant,
  askAssistantWithAudio,
  testAiConnection,
  classifyDesktopItems,
  getContextSuggestions
};
