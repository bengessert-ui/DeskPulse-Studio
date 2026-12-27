'use strict';

const https = require('https');

const GEMINI_TTS_MODELS = [
  'gemini-3.8-flash-lite-tts',
  'gemini-2.5-flash-preview-tts'
];

const DEFAULT_EDGE_VOICE = 'de-DE-SeraphinaMultilingualNeural';
const DEFAULT_GEMINI_VOICE = 'Aoede';
const GEMINI_TIMEOUT_MS = 10000;
const EDGE_TIMEOUT_MS = 9000;
const MAX_CACHE_ENTRIES = 32;
const MAX_SPEECH_CHARS = 700;

const NEURAL_VOICES = [
  {
    id: 'auto',
    name: '✨ Auto (Beste Neural-Stimme)',
    engine: 'auto',
    gender: 'female',
    desc: 'Nutzt Gemini HD-Stimme (mit API-Key) oder Edge Neural Seraphina (kostenlos)'
  },
  // Gemini Neural HD Voices
  {
    id: 'gemini:Aoede',
    name: 'Aoede (Gemini HD · Natürlich & Warm)',
    engine: 'gemini',
    gender: 'female',
    desc: 'Gemini Studio HD-Stimme · natürlich, warm & ausdrucksstark'
  },
  {
    id: 'gemini:Zephyr',
    name: 'Zephyr (Gemini HD · Klar & Modern)',
    engine: 'gemini',
    gender: 'female',
    desc: 'Gemini Studio HD-Stimme · klar, modern & hell'
  },
  {
    id: 'gemini:Puck',
    name: 'Puck (Gemini HD · Lebendig & Freundlich)',
    engine: 'gemini',
    gender: 'male',
    desc: 'Gemini Studio HD-Stimme · lebendig & freundlich'
  },
  {
    id: 'gemini:Kore',
    name: 'Kore (Gemini HD · Ruhig & Präzise)',
    engine: 'gemini',
    gender: 'female',
    desc: 'Gemini Studio HD-Stimme · ruhig, ausgewogen & präzise'
  },
  {
    id: 'gemini:Fenrir',
    name: 'Fenrir (Gemini HD · Männlich & Tief)',
    engine: 'gemini',
    gender: 'male',
    desc: 'Gemini Studio HD-Stimme · männlich, tief & souverän'
  },
  {
    id: 'gemini:Charon',
    name: 'Charon (Gemini HD · Männlich & Klar)',
    engine: 'gemini',
    gender: 'male',
    desc: 'Gemini Studio HD-Stimme · männlich, klar & informativ'
  },
  // Microsoft Edge Neural German Voices (100% Free, Zero API Key)
  {
    id: 'edge:de-DE-SeraphinaMultilingualNeural',
    name: 'Seraphina (Neural · Sehr natürlich, Weiblich)',
    engine: 'edge',
    gender: 'female',
    desc: 'Kostenlose Edge Neural-Stimme · sehr natürlich & mehrsprachig'
  },
  {
    id: 'edge:de-DE-FlorianMultilingualNeural',
    name: 'Florian (Neural · Sehr natürlich, Männlich)',
    engine: 'edge',
    gender: 'male',
    desc: 'Kostenlose Edge Neural-Stimme · sehr natürlich & mehrsprachig'
  },
  {
    id: 'edge:de-DE-KatjaNeural',
    name: 'Katja (Neural · Klar, Weiblich)',
    engine: 'edge',
    gender: 'female',
    desc: 'Kostenlose Edge Neural-Stimme · klar & gut verständlich'
  },
  {
    id: 'edge:de-DE-ConradNeural',
    name: 'Conrad (Neural · Tief, Männlich)',
    engine: 'edge',
    gender: 'male',
    desc: 'Kostenlose Edge Neural-Stimme · ruhig & tief'
  },
  {
    id: 'edge:de-DE-AmalaNeural',
    name: 'Amala (Neural · Weich, Weiblich)',
    engine: 'edge',
    gender: 'female',
    desc: 'Kostenlose Edge Neural-Stimme · weich & angenehm'
  },
  {
    id: 'edge:de-DE-KillianNeural',
    name: 'Killian (Neural · Modern, Männlich)',
    engine: 'edge',
    gender: 'male',
    desc: 'Kostenlose Edge Neural-Stimme · modern & direkt'
  },
  {
    id: 'edge:de-AT-IngridNeural',
    name: 'Ingrid (Neural · Österreich)',
    engine: 'edge',
    gender: 'female',
    desc: 'Kostenlose Edge Neural-Stimme · Deutsch (Österreich)'
  },
  {
    id: 'edge:de-CH-LeniNeural',
    name: 'Leni (Neural · Schweiz)',
    engine: 'edge',
    gender: 'female',
    desc: 'Kostenlose Edge Neural-Stimme · Deutsch (Schweiz)'
  }
];

const VALID_VOICE_IDS = new Set(NEURAL_VOICES.map((v) => v.id));

// In-memory LRU Cache (max 32 entries)
const lruCache = new Map();

function cacheGet(key) {
  if (!lruCache.has(key)) return null;
  const val = lruCache.get(key);
  lruCache.delete(key);
  lruCache.set(key, val);
  return { ...val, cached: true };
}

function cacheSet(key, value) {
  if (!key || !value) return;
  if (lruCache.has(key)) {
    lruCache.delete(key);
  } else if (lruCache.size >= MAX_CACHE_ENTRIES) {
    const oldestKey = lruCache.keys().next().value;
    if (oldestKey !== undefined) lruCache.delete(oldestKey);
  }
  lruCache.set(key, value);
}

/**
 * Cleans markdown, code blocks, URLs, bullets and excessive emojis so neural TTS
 * reads answers smoothly and naturally, trimming cleanly on a sentence boundary.
 */
function cleanTextForSpeech(raw) {
  if (raw === null || raw === undefined) return '';
  let text = String(raw);

  // Strip fenced code blocks
  text = text.replace(/```[\s\S]*?```/g, ' ');
  // Strip inline backticks while keeping code content readable
  text = text.replace(/`([^`]+)`/g, '$1');
  // Markdown images and links -> keep readable label
  text = text.replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1');
  text = text.replace(/\[([^\]]+)\]\([^)]*\)/g, '$1');
  // Strip bare URLs
  text = text.replace(/\bhttps?:\/\/\S+/gi, ' ');
  text = text.replace(/\bwww\.\S+/gi, ' ');
  // Strip list bullets at line starts
  text = text.replace(/^\s*[-•▪◦●◆▶▸*+]+\s+/gm, '');
  // Strip markdown emphasis, headers, blockquotes, strikethrough, pipes
  text = text.replace(/[*_~#>|]+/g, ' ');
  // Strip emojis, pictographs, dingbats, variation selectors, ZWJ
  text = text.replace(/[\u{1F300}-\u{1FAFF}\u{2600}-\u{27BF}\u{FE0E}\u{FE0F}\u{200D}]+/gu, ' ');
  // Normalize whitespace & punctuation spacing
  text = text.replace(/\s+/g, ' ').replace(/\s+([,.;:!?])/g, '$1').trim();

  if (text.length <= MAX_SPEECH_CHARS) {
    return text;
  }

  // Trim cleanly to <= 700 chars on a sentence boundary if possible
  const slice = text.slice(0, MAX_SPEECH_CHARS);
  let cutIdx = -1;
  const sentenceEndRe = /[.!?](?:\s|$)/g;
  let match;
  while ((match = sentenceEndRe.exec(slice)) !== null) {
    if (match.index >= 240) {
      cutIdx = match.index + 1;
    }
  }
  if (cutIdx > 0) {
    return slice.slice(0, cutIdx).trim();
  }

  // Fallback to last word boundary
  const lastSpace = slice.lastIndexOf(' ');
  if (lastSpace >= 400) {
    return slice.slice(0, lastSpace).trim();
  }
  return slice.trim();
}

function escapeXml(str) {
  return String(str || '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

function clampRate(rate) {
  const n = Number(rate);
  if (!Number.isFinite(n)) return 1.0;
  return Math.max(0.7, Math.min(1.5, n));
}

function rateToEdgePercent(rate) {
  const pct = Math.round((clampRate(rate) - 1.0) * 100);
  return `${pct >= 0 ? '+' : ''}${pct}%`;
}

/**
 * Wraps raw 16-bit PCM bytes in a valid 44-byte RIFF/WAVE header so HTML5 <audio>
 * can play Gemini TTS audio natively.
 */
function wrapPcmAsWav(pcmBuffer, sampleRate = 24000, numChannels = 1, bitsPerSample = 16) {
  const dataSize = pcmBuffer.length;
  const byteRate = sampleRate * numChannels * (bitsPerSample / 8);
  const blockAlign = numChannels * (bitsPerSample / 8);

  const header = Buffer.alloc(44);
  header.write('RIFF', 0, 'ascii');
  header.writeUInt32LE(36 + dataSize, 4);
  header.write('WAVE', 8, 'ascii');
  header.write('fmt ', 12, 'ascii');
  header.writeUInt32LE(16, 16); // PCM subchunk1 size
  header.writeUInt16LE(1, 20);  // AudioFormat = 1 (PCM)
  header.writeUInt16LE(numChannels, 22);
  header.writeUInt32LE(sampleRate, 24);
  header.writeUInt32LE(byteRate, 28);
  header.writeUInt16LE(blockAlign, 32);
  header.writeUInt16LE(bitsPerSample, 34);
  header.write('data', 36, 'ascii');
  header.writeUInt32LE(dataSize, 40);

  return Buffer.concat([header, pcmBuffer]);
}

function postJsonHttps(urlStr, bodyObj, timeoutMs) {
  return new Promise((resolve, reject) => {
    const payload = Buffer.from(JSON.stringify(bodyObj), 'utf8');
    const urlObj = new URL(urlStr);
    let settled = false;

    const done = (err, res) => {
      if (settled) return;
      settled = true;
      clearTimeout(hardTimer);
      if (err) reject(err);
      else resolve(res);
    };

    const req = https.request(
      {
        protocol: urlObj.protocol,
        hostname: urlObj.hostname,
        port: urlObj.port || 443,
        path: `${urlObj.pathname}${urlObj.search}`,
        method: 'POST',
        headers: {
          'Content-Type': 'application/json; charset=utf-8',
          'Content-Length': payload.length
        }
      },
      (res) => {
        const chunks = [];
        res.on('data', (chunk) => chunks.push(chunk));
        res.on('end', () => {
          const raw = Buffer.concat(chunks).toString('utf8');
          if (res.statusCode < 200 || res.statusCode >= 300) {
            return done(new Error(`Gemini TTS HTTP ${res.statusCode}: ${raw.slice(0, 220)}`));
          }
          try {
            done(null, JSON.parse(raw));
          } catch (e) {
            done(new Error(`Gemini TTS JSON parse error: ${e.message}`));
          }
        });
        res.on('error', (err) => done(err));
      }
    );

    const hardTimer = setTimeout(() => {
      try { req.destroy(); } catch {}
      done(new Error(`Gemini TTS timed out after ${timeoutMs}ms`));
    }, timeoutMs);

    req.on('error', (err) => done(err));
    req.write(payload);
    req.end();
  });
}

async function synthesizeGemini({ text, voiceName, apiKey }) {
  const safeVoice = String(voiceName || DEFAULT_GEMINI_VOICE).trim() || DEFAULT_GEMINI_VOICE;
  let lastError = null;

  for (const model of GEMINI_TTS_MODELS) {
    try {
      const endpoint = `https://generativelanguage.googleapis.com/v1beta/models/${encodeURIComponent(model)}:generateContent?key=${encodeURIComponent(apiKey)}`;
      const body = {
        contents: [
          {
            role: 'user',
            parts: [{ text }]
          }
        ],
        generationConfig: {
          responseModalities: ['AUDIO'],
          speechConfig: {
            voiceConfig: {
              prebuiltVoiceConfig: {
                voiceName: safeVoice
              }
            }
          }
        }
      };

      const data = await postJsonHttps(endpoint, body, GEMINI_TIMEOUT_MS);
      const candidates = Array.isArray(data && data.candidates) ? data.candidates : [];
      const parts = (candidates[0] && candidates[0].content && Array.isArray(candidates[0].content.parts))
        ? candidates[0].content.parts
        : [];
      const audioPart = parts.find((p) => p && p.inlineData && p.inlineData.data);
      if (!audioPart) {
        throw new Error(`Gemini TTS (${model}) returned no audio data`);
      }

      const rawMime = String(audioPart.inlineData.mimeType || 'audio/L16;codec=pcm;rate=24000');
      const lowerMime = rawMime.toLowerCase();
      const rawB64 = String(audioPart.inlineData.data);

      // Already browser-playable container formats
      if (/^audio\/(wav|x-wav|mpeg|mp3|ogg|webm)\b/.test(lowerMime)) {
        const normalizedMime = lowerMime.startsWith('audio/mp3')
          ? 'audio/mpeg'
          : lowerMime.split(';')[0].trim();
        return {
          ok: true,
          mimeType: normalizedMime,
          audioBase64: rawB64,
          engine: 'gemini',
          voiceId: `gemini:${safeVoice}`,
          model
        };
      }

      // Raw PCM (e.g. audio/L16;codec=pcm;rate=24000) -> wrap in RIFF/WAVE header
      const rateMatch = /rate=(\d+)/i.exec(rawMime);
      const chanMatch = /channels=(\d+)/i.exec(rawMime);
      const sampleRate = rateMatch ? parseInt(rateMatch[1], 10) || 24000 : 24000;
      const numChannels = chanMatch ? parseInt(chanMatch[1], 10) || 1 : 1;
      const pcmBuf = Buffer.from(rawB64, 'base64');
      if (!pcmBuf.length) {
        throw new Error(`Gemini TTS (${model}) returned empty PCM buffer`);
      }
      const wavBuf = wrapPcmAsWav(pcmBuf, sampleRate, numChannels, 16);

      return {
        ok: true,
        mimeType: 'audio/wav',
        audioBase64: wavBuf.toString('base64'),
        engine: 'gemini',
        voiceId: `gemini:${safeVoice}`,
        model
      };
    } catch (err) {
      lastError = err;
    }
  }

  throw lastError || new Error('Gemini TTS failed');
}

async function synthesizeEdge({ text, edgeVoiceName, rate }) {
  const { MsEdgeTTS, OUTPUT_FORMAT } = require('msedge-tts');
  const voice = String(edgeVoiceName || DEFAULT_EDGE_VOICE).trim() || DEFAULT_EDGE_VOICE;
  const escapedText = escapeXml(text);
  const rateStr = rateToEdgePercent(rate);

  const tts = new MsEdgeTTS({
    connectionTimeoutMs: 7000,
    synthesisTimeoutMs: 8000
  });

  return new Promise((resolve, reject) => {
    let settled = false;

    const cleanup = () => {
      clearTimeout(hardTimer);
      try { tts.close(); } catch {}
    };

    const finishOk = (result) => {
      if (settled) return;
      settled = true;
      cleanup();
      resolve(result);
    };

    const finishErr = (err) => {
      if (settled) return;
      settled = true;
      cleanup();
      reject(err instanceof Error ? err : new Error(String(err || 'Edge TTS error')));
    };

    const hardTimer = setTimeout(() => {
      finishErr(new Error(`Edge TTS timed out after ${EDGE_TIMEOUT_MS}ms`));
    }, EDGE_TIMEOUT_MS);

    (async () => {
      try {
        await tts.setMetadata(voice, OUTPUT_FORMAT.AUDIO_24KHZ_48KBITRATE_MONO_MP3);
        if (settled) return;

        const { audioStream } = tts.toStream(escapedText, { rate: rateStr });
        const chunks = [];

        audioStream.on('data', (chunk) => {
          if (chunk && chunk.length) chunks.push(Buffer.from(chunk));
        });

        audioStream.once('error', (err) => {
          finishErr(err);
        });

        audioStream.once('end', () => {
          const audioBuf = Buffer.concat(chunks);
          if (!audioBuf.length) {
            return finishErr(new Error('Edge TTS returned empty audio stream'));
          }
          finishOk({
            ok: true,
            mimeType: 'audio/mpeg',
            audioBase64: audioBuf.toString('base64'),
            engine: 'edge',
            voiceId: `edge:${voice}`
          });
        });
      } catch (err) {
        finishErr(err);
      }
    })();
  });
}

async function synthesizeSpeech({ text, voiceId, rate, settings } = {}) {
  const clean = cleanTextForSpeech(text);
  if (!clean) {
    return { ok: false, fallbackLocal: false, error: 'Kein sprechbarer Text.' };
  }

  const safeSettings = (settings && typeof settings === 'object') ? settings : {};
  const numericRate = clampRate(rate !== undefined && rate !== null ? rate : safeSettings.aiTtsRate);
  const rateKey = numericRate.toFixed(2);

  const requestedRaw = String(voiceId || safeSettings.aiTtsVoice || 'auto').trim() || 'auto';
  const hasGeminiKey = Boolean(
    safeSettings.aiProvider === 'gemini' &&
    typeof safeSettings.aiApiKey === 'string' &&
    safeSettings.aiApiKey.trim().length > 10
  );

  // Resolve primary target voice
  let resolvedVoice;
  if (requestedRaw === 'auto') {
    resolvedVoice = hasGeminiKey
      ? `gemini:${DEFAULT_GEMINI_VOICE}`
      : `edge:${DEFAULT_EDGE_VOICE}`;
  } else if (requestedRaw.startsWith('gemini:')) {
    resolvedVoice = hasGeminiKey
      ? requestedRaw
      : `edge:${DEFAULT_EDGE_VOICE}`;
  } else if (requestedRaw.startsWith('edge:')) {
    resolvedVoice = requestedRaw;
  } else if (VALID_VOICE_IDS.has(requestedRaw)) {
    resolvedVoice = requestedRaw;
  } else {
    resolvedVoice = `edge:${DEFAULT_EDGE_VOICE}`;
  }

  // Check primary LRU cache
  const primaryCacheKey = `${resolvedVoice}|${rateKey}|${clean}`;
  const cachedPrimary = cacheGet(primaryCacheKey);
  if (cachedPrimary) return cachedPrimary;

  let lastError = null;

  // 1. Gemini HD path (if resolved to gemini:*)
  if (resolvedVoice.startsWith('gemini:') && hasGeminiKey) {
    const geminiVoiceName = resolvedVoice.slice('gemini:'.length) || DEFAULT_GEMINI_VOICE;
    try {
      const geminiRes = await synthesizeGemini({
        text: clean,
        voiceName: geminiVoiceName,
        apiKey: safeSettings.aiApiKey.trim()
      });
      cacheSet(primaryCacheKey, geminiRes);
      return geminiRes;
    } catch (err) {
      lastError = err;
      // Seamless automatic fallback to Edge Neural Seraphina
    }

    const fallbackVoiceId = `edge:${DEFAULT_EDGE_VOICE}`;
    const fallbackCacheKey = `${fallbackVoiceId}|${rateKey}|${clean}`;
    const cachedFallback = cacheGet(fallbackCacheKey);
    if (cachedFallback) return cachedFallback;

    try {
      const edgeFallbackRes = await synthesizeEdge({
        text: clean,
        edgeVoiceName: DEFAULT_EDGE_VOICE,
        rate: numericRate
      });
      cacheSet(fallbackCacheKey, edgeFallbackRes);
      return edgeFallbackRes;
    } catch (edgeErr) {
      lastError = edgeErr;
      return {
        ok: false,
        fallbackLocal: true,
        error: lastError ? lastError.message : 'Neural TTS fehlgeschlagen'
      };
    }
  }

  // 2. Microsoft Edge Neural path
  const edgeVoiceName = resolvedVoice.startsWith('edge:')
    ? resolvedVoice.slice('edge:'.length)
    : DEFAULT_EDGE_VOICE;

  try {
    const edgeRes = await synthesizeEdge({
      text: clean,
      edgeVoiceName,
      rate: numericRate
    });
    cacheSet(primaryCacheKey, edgeRes);
    return edgeRes;
  } catch (err) {
    lastError = err;
    // If a non-default Edge voice failed, try Seraphina once before giving up
    if (edgeVoiceName !== DEFAULT_EDGE_VOICE) {
      const defaultKey = `edge:${DEFAULT_EDGE_VOICE}|${rateKey}|${clean}`;
      const cachedDef = cacheGet(defaultKey);
      if (cachedDef) return cachedDef;
      try {
        const defaultRes = await synthesizeEdge({
          text: clean,
          edgeVoiceName: DEFAULT_EDGE_VOICE,
          rate: numericRate
        });
        cacheSet(defaultKey, defaultRes);
        return defaultRes;
      } catch (fallbackErr) {
        lastError = fallbackErr;
      }
    }
  }

  return {
    ok: false,
    fallbackLocal: true,
    error: lastError ? lastError.message : 'Neural TTS nicht erreichbar'
  };
}

module.exports = {
  NEURAL_VOICES,
  synthesizeSpeech,
  cleanTextForSpeech
};
