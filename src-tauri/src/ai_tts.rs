use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chrono::{Datelike, Local, NaiveDate, Timelike};
use futures_util::{SinkExt, StreamExt};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

// ============================================================================
// Constants & Shared HTTP Client
// ============================================================================

pub const DEFAULT_GEMINI_MODEL: &str = "gemini-3.5-flash-lite";
pub const GEMINI_FALLBACK_MODELS: &[&str] = &[
    "gemini-3.5-flash-lite",
    "gemini-3-flash-preview",
    "gemini-3.1-flash-lite",
    "gemini-flash-lite-latest",
];
pub const DEFAULT_OPENAI_MODEL: &str = "gpt-4o-mini";

const API_TIMEOUT_SECS: u64 = 28;
const GEMINI_TTS_MODELS: &[&str] = &[
    "gemini-3.8-flash-lite-tts",
    "gemini-2.5-flash-preview-tts",
    "gemini-3.8-flash-tts",
    "gemini-3.1-flash-tts-preview",
];
const DEFAULT_EDGE_VOICE: &str = "de-DE-SeraphinaMultilingualNeural";
const DEFAULT_GEMINI_VOICE: &str = "Aoede";
const EDGE_TRUSTED_CLIENT_TOKEN: &str = "6A5AA1D4EAFF4E9FB37E23D68491D6F4";
const EDGE_CHROMIUM_FULL_VERSION: &str = "130.0.2849.68";
const MAX_TTS_CACHE_ENTRIES: usize = 32;
const MAX_SPEECH_CHARS: usize = 700;

const CATEGORIES: &[&str] = &[
    "Spiele",
    "Programme & Tools",
    "Ordner & Projekte",
    "Medien & Screenshots",
    "Dokumente",
    "Sonstiges",
];

static HTTP_CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .use_rustls_tls()
        .pool_idle_timeout(Duration::from_secs(30))
        .user_agent("DeskPulse-Studio/3.0")
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

// ============================================================================
// Public Types (100% compatible with DeskPulse frontend JSON shapes)
// ============================================================================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NeuralVoice {
    pub id: &'static str,
    pub name: &'static str,
    pub engine: &'static str,
    pub gender: &'static str,
    pub desc: &'static str,
}

pub const NEURAL_VOICES: &[NeuralVoice] = &[
    NeuralVoice {
        id: "auto",
        name: "✨ Auto (Beste Neural-Stimme)",
        engine: "auto",
        gender: "female",
        desc: "Nutzt Gemini HD-Stimme (mit API-Key) oder Edge Neural Seraphina (kostenlos)",
    },
    NeuralVoice {
        id: "gemini:Aoede",
        name: "Aoede (Gemini HD · Natürlich & Warm)",
        engine: "gemini",
        gender: "female",
        desc: "Gemini Studio HD-Stimme · natürlich, warm & ausdrucksstark",
    },
    NeuralVoice {
        id: "gemini:Zephyr",
        name: "Zephyr (Gemini HD · Klar & Modern)",
        engine: "gemini",
        gender: "female",
        desc: "Gemini Studio HD-Stimme · klar, modern & hell",
    },
    NeuralVoice {
        id: "gemini:Puck",
        name: "Puck (Gemini HD · Lebendig & Freundlich)",
        engine: "gemini",
        gender: "male",
        desc: "Gemini Studio HD-Stimme · lebendig & freundlich",
    },
    NeuralVoice {
        id: "gemini:Kore",
        name: "Kore (Gemini HD · Ruhig & Präzise)",
        engine: "gemini",
        gender: "female",
        desc: "Gemini Studio HD-Stimme · ruhig, ausgewogen & präzise",
    },
    NeuralVoice {
        id: "gemini:Fenrir",
        name: "Fenrir (Gemini HD · Männlich & Tief)",
        engine: "gemini",
        gender: "male",
        desc: "Gemini Studio HD-Stimme · männlich, tief & souverän",
    },
    NeuralVoice {
        id: "gemini:Charon",
        name: "Charon (Gemini HD · Männlich & Klar)",
        engine: "gemini",
        gender: "male",
        desc: "Gemini Studio HD-Stimme · männlich, klar & informativ",
    },
    NeuralVoice {
        id: "edge:de-DE-SeraphinaMultilingualNeural",
        name: "Seraphina (Neural · Sehr natürlich, Weiblich)",
        engine: "edge",
        gender: "female",
        desc: "Kostenlose Edge Neural-Stimme · sehr natürlich & mehrsprachig",
    },
    NeuralVoice {
        id: "edge:de-DE-FlorianMultilingualNeural",
        name: "Florian (Neural · Sehr natürlich, Männlich)",
        engine: "edge",
        gender: "male",
        desc: "Kostenlose Edge Neural-Stimme · sehr natürlich & mehrsprachig",
    },
    NeuralVoice {
        id: "edge:de-DE-KatjaNeural",
        name: "Katja (Neural · Klar, Weiblich)",
        engine: "edge",
        gender: "female",
        desc: "Kostenlose Edge Neural-Stimme · klar & gut verständlich",
    },
    NeuralVoice {
        id: "edge:de-DE-ConradNeural",
        name: "Conrad (Neural · Tief, Männlich)",
        engine: "edge",
        gender: "male",
        desc: "Kostenlose Edge Neural-Stimme · ruhig & tief",
    },
    NeuralVoice {
        id: "edge:de-DE-AmalaNeural",
        name: "Amala (Neural · Weich, Weiblich)",
        engine: "edge",
        gender: "female",
        desc: "Kostenlose Edge Neural-Stimme · weich & angenehm",
    },
    NeuralVoice {
        id: "edge:de-DE-KillianNeural",
        name: "Killian (Neural · Modern, Männlich)",
        engine: "edge",
        gender: "male",
        desc: "Kostenlose Edge Neural-Stimme · modern & direkt",
    },
    NeuralVoice {
        id: "edge:de-AT-IngridNeural",
        name: "Ingrid (Neural · Österreich)",
        engine: "edge",
        gender: "female",
        desc: "Kostenlose Edge Neural-Stimme · Deutsch (Österreich)",
    },
    NeuralVoice {
        id: "edge:de-CH-LeniNeural",
        name: "Leni (Neural · Schweiz)",
        engine: "edge",
        gender: "female",
        desc: "Kostenlose Edge Neural-Stimme · Deutsch (Schweiz)",
    },
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSettings {
    #[serde(default)]
    pub ai_api_key: Option<String>,
    #[serde(default)]
    pub ai_provider: Option<String>,
    #[serde(default)]
    pub ai_model: Option<String>,
    #[serde(default)]
    pub ai_endpoint: Option<String>,
    #[serde(default)]
    pub ai_base_url: Option<String>,
    #[serde(default)]
    pub ai_tts_voice: Option<String>,
    #[serde(default)]
    pub ai_tts_rate: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurn {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiStats {
    #[serde(default)]
    pub cpu_percent: Option<f64>,
    #[serde(default)]
    pub mem_percent: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiContext {
    #[serde(default)]
    pub theme_id: Option<String>,
    #[serde(default)]
    pub fence_count: Option<usize>,
    #[serde(default)]
    pub widget_count: Option<usize>,
    #[serde(default)]
    pub fence_titles: Vec<String>,
    #[serde(default)]
    pub un_fenced_count: Option<usize>,
    #[serde(default)]
    pub gaming_mode: Option<bool>,
    #[serde(default)]
    pub stats: Option<AiStats>,
    #[serde(default)]
    pub screen_image_base64: Option<String>,
    #[serde(default)]
    pub history: Vec<ChatTurn>,
    #[serde(default)]
    pub memories: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiAction {
    #[serde(rename = "type")]
    pub action_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiAssistantResponse {
    pub ok: bool,
    pub answer: String,
    pub mode: String,
    pub provider: String,
    pub model: String,
    pub action: Option<AiAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<AiAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", rename = "memoriesSaved")]
    pub memories_saved: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_vision: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_used: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiAudioResponse {
    pub ok: bool,
    pub silent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsupported_audio: Option<bool>,
    pub mode: String,
    pub provider: String,
    pub model: String,
    pub transcript: String,
    pub answer: String,
    pub action: Option<AiAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<AiAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", rename = "memoriesSaved")]
    pub memories_saved: Vec<String>,
    pub used_vision: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTestConnectionResponse {
    pub ok: bool,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopItemInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub original_path: Option<String>,
    #[serde(default)]
    pub target_path: Option<String>,
    #[serde(default)]
    pub is_directory: bool,
    #[serde(default)]
    pub mtime: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FenceInput {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub items: Vec<DesktopItemInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassifySuggestion {
    pub item: DesktopItemInput,
    pub target_fence_id: Option<String>,
    pub target_fence_title: String,
    pub category: String,
    pub reason: String,
    pub is_new_fence: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassifySummary {
    pub total: usize,
    pub by_category: HashMap<String, usize>,
    pub new_fences_proposed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassifyResult {
    pub suggestions: Vec<ClassifySuggestion>,
    pub summary: ClassifySummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSuggestionItem {
    pub id: String,
    pub name: String,
    pub path: String,
    pub is_directory: bool,
    pub source: String,
    pub fence_title: Option<String>,
    pub score: i32,
    pub reason: String,
    pub period: String,
    pub is_system_fallback: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSuggestionsResult {
    pub period: String,
    pub label: String,
    pub hour: u32,
    pub suggestions: Vec<ContextSuggestionItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TtsResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_local: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// ============================================================================
// 1. Safe Math Expression Evaluator (Zero eval)
// ============================================================================

#[derive(Debug, Clone)]
enum MathToken {
    Num(f64),
    Ident(String),
    Op(char),
}

fn replace_german_decimal_commas(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    for i in 0..chars.len() {
        if chars[i] == ','
            && i > 0
            && i + 1 < chars.len()
            && chars[i - 1].is_ascii_digit()
            && chars[i + 1].is_ascii_digit()
        {
            out.push('.');
        } else {
            out.push(chars[i]);
        }
    }
    out
}

fn replace_word_ci(input: &str, word: &str, replacement: &str) -> String {
    let lower = input.to_lowercase();
    let wlen = word.len();
    let mut result = String::with_capacity(input.len());
    let mut i = 0;
    let bytes = input.as_bytes();
    while i < input.len() {
        if lower[i..].starts_with(word) {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let next_idx = i + wlen;
            let next_ok = next_idx >= input.len() || !bytes[next_idx].is_ascii_alphanumeric();
            if prev_ok && next_ok {
                result.push_str(replacement);
                i += wlen;
                continue;
            }
        }
        if let Some(ch) = input[i..].chars().next() {
            result.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    result
}

fn safe_evaluate_math(raw_expr: &str) -> Option<f64> {
    let trimmed = raw_expr.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut expr = trimmed
        .replace('×', "*")
        .replace('÷', "/")
        .replace(['–', '—'], "-")
        .replace("**", "^");
    expr = replace_german_decimal_commas(&expr);
    expr = replace_word_ci(&expr, "pi", &std::f64::consts::PI.to_string());

    // Handle "19% von 240" or "20% of 85"
    let lower = expr.to_lowercase();
    for sep in ["% von ", "% of "] {
        if let Some(idx) = lower.find(sep) {
            let left = expr[..idx].trim().parse::<f64>().ok();
            let right = expr[idx + sep.len()..].trim().parse::<f64>().ok();
            if let (Some(pct), Some(base)) = (left, right) {
                let res = (pct / 100.0) * base;
                return res.is_finite().then_some(res);
            }
        }
    }

    // Handle "240 + 19%" or "240 - 10%"
    if expr.ends_with('%') {
        let without_pct = expr[..expr.len() - 1].trim();
        for (pos, ch) in without_pct.char_indices().rev() {
            if pos > 0 && (ch == '+' || ch == '-') {
                let left = without_pct[..pos].trim().parse::<f64>().ok();
                let right = without_pct[pos + 1..].trim().parse::<f64>().ok();
                if let (Some(base), Some(pct)) = (left, right) {
                    let sign = if ch == '-' { -1.0 } else { 1.0 };
                    let res = base * (1.0 + sign * (pct / 100.0));
                    return res.is_finite().then_some(res);
                }
            }
        }
    }

    // Tokenize
    let chars: Vec<char> = expr.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch.is_ascii_digit() || ch == '.' {
            let mut num_str = String::new();
            let mut dots = 0;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                if chars[i] == '.' {
                    dots += 1;
                    if dots > 1 {
                        return None;
                    }
                }
                num_str.push(chars[i]);
                i += 1;
            }
            if num_str == "." {
                return None;
            }
            let val = num_str.parse::<f64>().ok()?;
            tokens.push(MathToken::Num(val));
            continue;
        }
        if ch.is_ascii_alphabetic() {
            let mut ident = String::new();
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                ident.push(chars[i]);
                i += 1;
            }
            if ident == "e" {
                tokens.push(MathToken::Num(std::f64::consts::E));
            } else {
                tokens.push(MathToken::Ident(ident.to_lowercase()));
            }
            continue;
        }
        if "+-*/^()%".contains(ch) {
            tokens.push(MathToken::Op(ch));
            i += 1;
            continue;
        }
        return None;
    }

    if tokens.is_empty() {
        return None;
    }

    struct Parser<'a> {
        tokens: &'a [MathToken],
        pos: usize,
    }

    impl<'a> Parser<'a> {
        fn peek(&self) -> Option<&MathToken> {
            self.tokens.get(self.pos)
        }
        fn consume(&mut self) -> Option<MathToken> {
            let tok = self.tokens.get(self.pos).cloned();
            if tok.is_some() {
                self.pos += 1;
            }
            tok
        }
        fn parse_expr(&mut self) -> Result<f64, ()> {
            let mut left = self.parse_term()?;
            while let Some(MathToken::Op(op @ ('+' | '-'))) = self.peek().cloned() {
                self.consume();
                let right = self.parse_term()?;
                left = if op == '+' { left + right } else { left - right };
            }
            Ok(left)
        }
        fn parse_term(&mut self) -> Result<f64, ()> {
            let mut left = self.parse_power()?;
            while let Some(MathToken::Op(op @ ('*' | '/' | '%'))) = self.peek().cloned() {
                self.consume();
                let right = self.parse_power()?;
                match op {
                    '*' => left *= right,
                    '/' => {
                        if right == 0.0 {
                            return Err(());
                        }
                        left /= right;
                    }
                    '%' => left %= right,
                    _ => unreachable!(),
                }
            }
            Ok(left)
        }
        fn parse_power(&mut self) -> Result<f64, ()> {
            let base = self.parse_unary()?;
            if matches!(self.peek(), Some(MathToken::Op('^'))) {
                self.consume();
                let exp = self.parse_power()?;
                Ok(base.powf(exp))
            } else {
                Ok(base)
            }
        }
        fn parse_unary(&mut self) -> Result<f64, ()> {
            if let Some(MathToken::Op(op @ ('+' | '-'))) = self.peek().cloned() {
                self.consume();
                let val = self.parse_unary()?;
                return Ok(if op == '-' { -val } else { val });
            }
            self.parse_primary()
        }
        fn parse_primary(&mut self) -> Result<f64, ()> {
            match self.peek().cloned() {
                Some(MathToken::Num(n)) => {
                    self.consume();
                    if matches!(self.peek(), Some(MathToken::Op('%'))) {
                        self.consume();
                        Ok(n / 100.0)
                    } else {
                        Ok(n)
                    }
                }
                Some(MathToken::Ident(name)) => {
                    self.consume();
                    if !matches!(self.peek(), Some(MathToken::Op('('))) {
                        return Err(());
                    }
                    self.consume();
                    let arg = self.parse_expr()?;
                    if !matches!(self.peek(), Some(MathToken::Op(')'))) {
                        return Err(());
                    }
                    self.consume();
                    let val = match name.as_str() {
                        "sqrt" => arg.sqrt(),
                        "abs" => arg.abs(),
                        "round" => arg.round(),
                        "floor" => arg.floor(),
                        "ceil" => arg.ceil(),
                        "sin" => (arg * std::f64::consts::PI / 180.0).sin(),
                        "cos" => (arg * std::f64::consts::PI / 180.0).cos(),
                        "tan" => (arg * std::f64::consts::PI / 180.0).tan(),
                        "log" => arg.log10(),
                        "ln" => arg.ln(),
                        _ => return Err(()),
                    };
                    Ok(val)
                }
                Some(MathToken::Op('(')) => {
                    self.consume();
                    let val = self.parse_expr()?;
                    if !matches!(self.peek(), Some(MathToken::Op(')'))) {
                        return Err(());
                    }
                    self.consume();
                    Ok(val)
                }
                _ => Err(()),
            }
        }
    }

    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
    };
    let result = parser.parse_expr().ok()?;
    if parser.pos != tokens.len() || !result.is_finite() {
        return None;
    }
    Some(result)
}

fn format_number_de(num: f64) -> String {
    if !num.is_finite() {
        return num.to_string();
    }
    if num.abs() >= 1e9 || (num.abs() > 0.0 && num.abs() < 1e-6) {
        return format!("{:.4e}", num).replace('.', ",");
    }
    let rounded = (num * 1_000_000.0).round() / 1_000_000.0;
    let s = format!("{:.6}", rounded);
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    let normalized = if trimmed == "-0" { "0" } else { trimmed };
    normalized.replace('.', ",")
}

// ============================================================================
// 2. Unit Converter
// ============================================================================

fn lookup_linear_unit(unit: &str) -> Option<(&'static str, f64)> {
    match unit {
        // Length (base: meter)
        "mm" | "millimeter" => Some(("Länge", 0.001)),
        "cm" | "zentimeter" | "centimeter" => Some(("Länge", 0.01)),
        "m" | "meter" => Some(("Länge", 1.0)),
        "km" | "kilometer" => Some(("Länge", 1000.0)),
        "in" | "inch" | "inches" | "zoll" => Some(("Länge", 0.0254)),
        "ft" | "foot" | "feet" | "fuss" | "fuß" => Some(("Länge", 0.3048)),
        "yd" | "yard" | "yards" => Some(("Länge", 0.9144)),
        "mi" | "mile" | "miles" | "meile" | "meilen" => Some(("Länge", 1609.344)),
        // Weight (base: gram)
        "mg" | "milligramm" => Some(("Gewicht", 0.001)),
        "g" | "gramm" | "gram" => Some(("Gewicht", 1.0)),
        "kg" | "kilogramm" | "kilo" => Some(("Gewicht", 1000.0)),
        "t" | "tonne" | "tonnen" => Some(("Gewicht", 1_000_000.0)),
        "oz" | "unze" | "unzen" => Some(("Gewicht", 28.349523125)),
        "lb" | "lbs" | "pfund" | "pound" | "pounds" => Some(("Gewicht", 453.59237)),
        // Data (base: byte)
        "b" | "byte" | "bytes" => Some(("Speicher", 1.0)),
        "kb" | "kib" => Some(("Speicher", 1024.0)),
        "mb" | "mib" => Some(("Speicher", 1024.0 * 1024.0)),
        "gb" | "gib" => Some(("Speicher", 1024.0 * 1024.0 * 1024.0)),
        "tb" | "tib" => Some(("Speicher", 1024.0 * 1024.0 * 1024.0 * 1024.0)),
        // Speed (base: m/s)
        "m/s" | "ms_speed" => Some(("Geschwindigkeit", 1.0)),
        "km/h" | "kmh" => Some(("Geschwindigkeit", 1.0 / 3.6)),
        "mph" => Some(("Geschwindigkeit", 0.44704)),
        "kn" | "knoten" | "knots" => Some(("Geschwindigkeit", 0.514444)),
        // Time (base: second)
        "ms" => Some(("Zeit", 0.001)),
        "s" | "sec" | "sek" | "sekunde" | "sekunden" | "seconds" => Some(("Zeit", 1.0)),
        "min" | "minute" | "minuten" | "minutes" => Some(("Zeit", 60.0)),
        "h" | "std" | "stunde" | "stunden" | "hour" | "hours" => Some(("Zeit", 3600.0)),
        "d" | "tag" | "tage" | "day" | "days" => Some(("Zeit", 86400.0)),
        "w" | "woche" | "wochen" | "week" | "weeks" => Some(("Zeit", 604800.0)),
        // Volume (base: liter)
        "ml" | "milliliter" => Some(("Volumen", 0.001)),
        "cl" => Some(("Volumen", 0.01)),
        "l" | "liter" | "litre" => Some(("Volumen", 1.0)),
        "gal" | "gallone" | "gallonen" => Some(("Volumen", 3.785411784)),
        "cup" | "cups" => Some(("Volumen", 0.2365882365)),
        // Area (base: m^2)
        "cm2" | "cm²" => Some(("Fläche", 0.0001)),
        "m2" | "m²" | "qm" => Some(("Fläche", 1.0)),
        "ha" | "hektar" => Some(("Fläche", 10000.0)),
        "km2" | "km²" => Some(("Fläche", 1_000_000.0)),
        "ft2" | "ft²" | "sqft" => Some(("Fläche", 0.09290304)),
        _ => None,
    }
}

fn normalize_temp_unit(u: &str) -> Option<&'static str> {
    let clean = u.to_lowercase();
    let clean = clean.trim_start_matches('°');
    match clean {
        "c" | "celsius" => Some("°C"),
        "f" | "fahrenheit" => Some("°F"),
        "k" | "kelvin" => Some("K"),
        _ => None,
    }
}

fn strip_prefix_ci<'a>(s: &'a str, prefixes: &[&str]) -> &'a str {
    let lower = s.to_lowercase();
    for p in prefixes {
        if lower.starts_with(p) {
            return s[p.len()..].trim();
        }
    }
    s
}

fn try_unit_conversion(prompt: &str) -> Option<String> {
    let mut cleaned = prompt.trim();
    cleaned = strip_prefix_ci(
        cleaned,
        &[
            "wie viele sind ",
            "wie viel sind ",
            "konvertiere ",
            "convert ",
            "rechne ",
            "wandle ",
        ],
    );
    cleaned = cleaned.trim_end_matches('?').trim();
    if cleaned.to_lowercase().ends_with(" um") {
        cleaned = cleaned[..cleaned.len() - 3].trim();
    }

    // Parse leading number
    let mut num_end = 0;
    for (idx, ch) in cleaned.char_indices() {
        if (idx == 0 && ch == '-') || ch.is_ascii_digit() || ch == '.' || ch == ',' {
            num_end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if num_end == 0 {
        return None;
    }
    let value: f64 = cleaned[..num_end].replace(',', ".").parse().ok()?;
    if !value.is_finite() {
        return None;
    }

    let rest = cleaned[num_end..].trim();
    let parts: Vec<&str> = rest.split_whitespace().collect();
    if parts.len() != 3 {
        return None;
    }
    let sep = parts[1].to_lowercase();
    if !matches!(sep.as_str(), "in" | "to" | "zu" | "nach" | "=") {
        return None;
    }

    let raw_from = parts[0];
    let raw_to = parts[2];

    if let (Some(t_from), Some(t_to)) = (normalize_temp_unit(raw_from), normalize_temp_unit(raw_to))
    {
        let celsius = match t_from {
            "°F" => (value - 32.0) * (5.0 / 9.0),
            "K" => value - 273.15,
            _ => value,
        };
        let out = match t_to {
            "°F" => celsius * (9.0 / 5.0) + 32.0,
            "K" => celsius + 273.15,
            _ => celsius,
        };
        return Some(format!(
            "{} {} = **{} {}**",
            format_number_de(value),
            t_from,
            format_number_de(out),
            t_to
        ));
    }

    let from_key = raw_from.to_lowercase();
    let to_key = raw_to.to_lowercase();
    if let (Some((g1, f1)), Some((g2, f2))) =
        (lookup_linear_unit(&from_key), lookup_linear_unit(&to_key))
    {
        if g1 == g2 {
            let converted = (value * f1) / f2;
            return Some(format!(
                "{} {} = **{} {}** ({})",
                format_number_de(value),
                raw_from,
                format_number_de(converted),
                raw_to,
                g1
            ));
        }
    }
    None
}

// ============================================================================
// 3. Date, Time & Calendar Helpers
// ============================================================================

fn try_date_and_calendar(prompt: &str) -> Option<String> {
    let lower = prompt.to_lowercase();
    let lower_trim = lower.trim();
    let now = Local::now();
    let today = now.date_naive();

    // Countdown
    let countdown_target = ["wie viele tage bis ", "tage bis ", "countdown ", "days until "]
        .iter()
        .find_map(|prefix| {
            lower_trim
                .find(prefix)
                .map(|i| lower_trim[i + prefix.len()..].trim_end_matches('?').trim())
        });

    if let Some(target_raw) = countdown_target {
        let mut target_date: Option<NaiveDate> = None;
        let mut label = target_raw.to_string();
        if target_raw.contains("weihnacht") || target_raw.contains("christmas") {
            let mut d = NaiveDate::from_ymd_opt(today.year(), 12, 24)?;
            if d < today {
                d = NaiveDate::from_ymd_opt(today.year() + 1, 12, 24)?;
            }
            target_date = Some(d);
            label = "Heiligabend (24.12.)".to_string();
        } else if target_raw.contains("silvester") || target_raw.contains("new year's eve") {
            let mut d = NaiveDate::from_ymd_opt(today.year(), 12, 31)?;
            if d < today {
                d = NaiveDate::from_ymd_opt(today.year() + 1, 12, 31)?;
            }
            target_date = Some(d);
            label = "Silvester (31.12.)".to_string();
        } else if target_raw.contains("neujahr") || target_raw.contains("new year") {
            let d = NaiveDate::from_ymd_opt(today.year() + 1, 1, 1)?;
            target_date = Some(d);
            label = format!("Neujahr (01.01.{})", today.year() + 1);
        } else if let Ok(d) = NaiveDate::parse_from_str(target_raw, "%Y-%m-%d") {
            target_date = Some(d);
        } else {
            // DD.MM. or DD.MM.YYYY
            let dot_parts: Vec<&str> = target_raw.split('.').collect();
            if dot_parts.len() >= 2 {
                if let (Ok(day), Ok(month)) =
                    (dot_parts[0].parse::<u32>(), dot_parts[1].parse::<u32>())
                {
                    let explicit_year = dot_parts
                        .get(2)
                        .and_then(|y| if y.is_empty() { None } else { y.parse::<i32>().ok() });
                    let mut year = explicit_year.unwrap_or_else(|| today.year());
                    if year < 100 {
                        year += 2000;
                    }
                    if let Some(mut d) = NaiveDate::from_ymd_opt(year, month, day) {
                        if explicit_year.is_none() && d < today {
                            if let Some(next_y) = NaiveDate::from_ymd_opt(year + 1, month, day) {
                                d = next_y;
                            }
                        }
                        label = format!("{:02}.{:02}.{}", day, month, d.year());
                        target_date = Some(d);
                    }
                }
            }
        }

        if let Some(d) = target_date {
            let diff = (d - today).num_days();
            if diff == 0 {
                return Some(format!("**Heute** ist {}!", label));
            } else if diff > 0 {
                let unit = if diff == 1 { "Tag" } else { "Tage" };
                return Some(format!(
                    "Bis **{}** sind es noch **{} {}**.",
                    label, diff, unit
                ));
            } else {
                let abs_diff = diff.abs();
                let unit = if abs_diff == 1 { "Tag" } else { "Tage" };
                return Some(format!(
                    "**{}** liegt **{} {}** zurück.",
                    label, abs_diff, unit
                ));
            }
        }
    }

    let exact_short = matches!(
        lower_trim.trim_end_matches('?'),
        "zeit" | "uhr" | "datum" | "heute" | "kw" | "time" | "date" | "today"
    );
    let contains_query = [
        "wie spät",
        "uhrzeit",
        "welches datum",
        "datum heute",
        "kalenderwoche",
        "welche kw",
        "wochentag",
        "welcher tag",
        "what time",
        "what date",
        "week number",
        "today's date",
    ]
    .iter()
    .any(|k| lower_trim.contains(k));

    if !exact_short && !contains_query {
        return None;
    }

    let day_name = match now.weekday() {
        chrono::Weekday::Mon => "Montag",
        chrono::Weekday::Tue => "Dienstag",
        chrono::Weekday::Wed => "Mittwoch",
        chrono::Weekday::Thu => "Donnerstag",
        chrono::Weekday::Fri => "Freitag",
        chrono::Weekday::Sat => "Samstag",
        chrono::Weekday::Sun => "Sonntag",
    };
    let months = [
        "Januar",
        "Februar",
        "März",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Dezember",
    ];
    let month_name = months
        .get(now.month0() as usize)
        .copied()
        .unwrap_or("Januar");
    let kw = now.iso_week().week();
    let day_of_year = now.ordinal();

    Some(format!(
        "Aktuell ist **{:02}:{:02} Uhr** – **{}, {}. {} {}** (KW **{}**, Tag {} des Jahres).",
        now.hour(),
        now.minute(),
        day_name,
        now.day(),
        month_name,
        now.year(),
        kw,
        day_of_year
    ))
}

// ============================================================================
// 4. Local Text Utilities
// ============================================================================

const STOPWORDS: &[&str] = &[
    "der", "die", "das", "ein", "eine", "einer", "einem", "einen", "und", "oder", "aber", "denn",
    "ich", "du", "er", "sie", "es", "wir", "ihr", "ist", "sind", "war", "waren", "sein", "hat",
    "haben", "hatte", "wird", "werden", "wurde", "mit", "von", "zu", "zur", "zum", "in", "im",
    "an", "am", "auf", "für", "bei", "nach", "über", "unter", "aus", "vor", "durch", "als", "wie",
    "auch", "nicht", "nur", "noch", "schon", "sehr", "mehr", "dass", "so", "dann", "wenn", "weil",
    "the", "and", "for", "that", "this", "with", "from", "are", "was", "were", "have", "has",
    "had", "not", "but", "you", "your", "can", "will", "all", "one", "about", "into", "out", "use",
];

fn split_sentences(text: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        cur.push(ch);
        if matches!(ch, '.' | '!' | '?') {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                sentences.push(trimmed.to_string());
            }
            cur.clear();
        }
    }
    let rem = cur.trim();
    if !rem.is_empty() {
        sentences.push(rem.to_string());
    }
    sentences
}

fn summarize_text_local(text: &str) -> String {
    let clean: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let sentences = split_sentences(&clean);
    if sentences.len() <= 2 {
        return format!("**Kurzfassung:**\n- {}", clean);
    }

    let stopwords: HashSet<&str> = STOPWORDS.iter().copied().collect();
    let tokenize = |s: &str| -> Vec<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() > 2 && !stopwords.contains(w))
            .map(String::from)
            .collect()
    };

    let mut freq: HashMap<String, usize> = HashMap::new();
    for s in &sentences {
        for w in tokenize(s) {
            *freq.entry(w).or_insert(0) += 1;
        }
    }

    let mut scored: Vec<(usize, &String, f64)> = sentences
        .iter()
        .enumerate()
        .map(|(idx, s)| {
            let words = tokenize(s);
            let sum: usize = words
                .iter()
                .map(|w| freq.get(w).copied().unwrap_or(0))
                .sum();
            let denom = (words.len() as f64).sqrt().max(1.0);
            let boost = if idx == 0 {
                1.25
            } else if idx + 1 == sentences.len() {
                1.1
            } else {
                1.0
            };
            (idx, s, (sum as f64 / denom) * boost)
        })
        .collect();

    let keep = ((sentences.len() as f64 * 0.35).ceil() as usize).clamp(2, 3);
    scored.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(keep);
    scored.sort_by_key(|x| x.0);

    let orig_words = clean.split_whitespace().count();
    let sum_words: usize = scored
        .iter()
        .map(|x| x.1.split_whitespace().count())
        .sum();
    let bullets = scored
        .iter()
        .map(|x| format!("- {}", x.1))
        .collect::<Vec<_>>()
        .join("\n");

    format!(
        "**Zusammenfassung** ({} → {} Wörter):\n{}",
        orig_words, sum_words, bullets
    )
}

fn match_command_prefix<'a>(prompt: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    let lower = prompt.to_lowercase();
    for p in prefixes {
        if lower.starts_with(p) {
            let rest = prompt[p.len()..].trim_start();
            let rest = rest
                .strip_prefix(':')
                .or_else(|| rest.strip_prefix('-'))
                .unwrap_or(rest)
                .trim();
            if !rest.is_empty() {
                return Some(rest);
            }
        }
    }
    None
}

fn try_text_utilities(prompt: &str) -> Option<String> {
    if let Some(body) = match_command_prefix(
        prompt,
        &[
            "wörter zählen",
            "zeichen zählen",
            "word count",
            "wordcount",
            "text stats",
            "text stat",
            "zähle",
        ],
    ) {
        let words = body.split_whitespace().count();
        let chars_with_spaces = body.chars().count();
        let chars_no_spaces = body.chars().filter(|c| !c.is_whitespace()).count();
        let lines = body.lines().count();
        let sentences = split_sentences(body).len();
        let read_sec = (((words as f64) / 200.0) * 60.0).round().max(1.0) as u64;
        let read_label = if read_sec < 60 {
            format!("{} Sek.", read_sec)
        } else {
            format!("{} Min.", (read_sec + 59) / 60)
        };
        return Some(format!(
            "**Text-Analyse:**\n- Wörter: **{}**\n- Zeichen: **{}** ({} ohne Leerzeichen)\n- Sätze: **{}** · Zeilen: **{}**\n- Geschätzte Lesezeit: **~{}**",
            words, chars_with_spaces, chars_no_spaces, sentences, lines, read_label
        ));
    }

    if let Some(body) = match_command_prefix(
        prompt,
        &[
            "zusammenfassen",
            "kurzfassung",
            "fasse zusammen",
            "summarize",
            "summary",
            "tldr",
        ],
    ) {
        if body.chars().count() >= 20 {
            return Some(summarize_text_local(body));
        }
    }

    if let Some(raw) = match_command_prefix(
        prompt,
        &[
            "text bereinigen",
            "bereinigen",
            "text aufräumen",
            "clean text",
            "leerzeichen entfernen",
            "duplikate entfernen",
        ],
    ) {
        let dedupe = prompt.to_lowercase().contains("duplikate");
        let mut lines: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for line in raw.lines() {
            let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
            if collapsed.is_empty() && lines.last().map(|l| l.is_empty()).unwrap_or(false) {
                continue;
            }
            if dedupe {
                let key = collapsed.to_lowercase();
                if key.is_empty() || !seen.insert(key) {
                    continue;
                }
            }
            lines.push(collapsed);
        }
        return Some(format!("**Bereinigter Text:**\n{}", lines.join("\n").trim()));
    }

    if let Some(raw) = match_command_prefix(
        prompt,
        &[
            "notiz formatieren",
            "checkliste",
            "checklist",
            "format note",
            "liste machen",
            "notiz",
            "to-do",
            "todo",
        ],
    ) {
        let parts: Vec<String> = raw
            .split(['\n', ';', ','])
            .map(|p| {
                p.trim()
                    .trim_start_matches(['-', '*', '•', '.', ')', ' '])
                    .trim()
                    .to_string()
            })
            .filter(|p| !p.is_empty())
            .collect();
        if !parts.is_empty() {
            let items = parts
                .iter()
                .map(|p| {
                    let mut chars = p.chars();
                    let cap = match chars.next() {
                        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                        None => String::new(),
                    };
                    format!("- [ ] {}", cap)
                })
                .collect::<Vec<_>>()
                .join("\n");
            return Some(format!(
                "**Formatierte Checkliste ({} Punkte):**\n{}",
                parts.len(),
                items
            ));
        }
    }

    None
}

// ============================================================================
// 5. Offline Desktop Commands & Smart Local Engine (April)
// ============================================================================

fn mk_action(action_type: &str, value: Option<Value>) -> AiAction {
    AiAction {
        action_type: action_type.into(),
        value,
        theme_id: None,
        id: None,
    }
}

fn extract_after_any(raw: &str, patterns: &[&str]) -> Option<String> {
    let lower = raw.to_lowercase();
    for pat in patterns {
        if let Some(pos) = lower.find(pat) {
            let end_idx = pos + pat.len();
            let slice = if raw.len() == lower.len() && raw.is_char_boundary(end_idx) {
                &raw[end_idx..]
            } else {
                &lower[end_idx..]
            };
            let rest = slice.trim().trim_end_matches(['?', '!', '.', ',']).trim();
            if !rest.is_empty() {
                return Some(rest.to_string());
            }
        }
    }
    None
}

fn extract_number_in_range(text: &str, min: i32, max: i32) -> Option<i32> {
    let mut num = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            num.push(ch);
        } else if !num.is_empty() {
            if let Ok(v) = num.parse::<i32>() {
                if (min..=max).contains(&v) {
                    return Some(v);
                }
            }
            num.clear();
        }
    }
    if !num.is_empty() {
        if let Ok(v) = num.parse::<i32>() {
            if (min..=max).contains(&v) {
                return Some(v);
            }
        }
    }
    None
}

fn try_desktop_command_or_tip(prompt: &str, context: &AiContext) -> Option<(String, Option<AiAction>)> {
    let raw_trimmed = prompt.trim();
    let lower = raw_trimmed.to_lowercase();
    let lower = lower.trim();

    // 1. Web / YouTube / Spotify / Wikipedia / Amazon Search
    if let Some(q) = extract_after_any(
        raw_trimmed,
        &[
            "suche auf youtube nach ",
            "such auf youtube nach ",
            "auf youtube nach ",
            "youtube suche nach ",
            "youtube suche ",
            "suche youtube ",
            "spiel auf youtube ",
            "spiele auf youtube ",
        ],
    ) {
        return Some((
            format!("Klar! Ich suche auf YouTube nach **{}**.", q),
            Some(mk_action("web_search", Some(json!({ "engine": "youtube", "query": q })))),
        ));
    }

    if let Some(q) = extract_after_any(
        raw_trimmed,
        &[
            "suche auf spotify nach ",
            "such auf spotify nach ",
            "auf spotify nach ",
            "spotify suche ",
            "spiel auf spotify ",
            "spiele auf spotify ",
        ],
    ) {
        return Some((
            format!("Ich suche auf Spotify nach **{}**.", q),
            Some(mk_action("web_search", Some(json!({ "engine": "spotify", "query": q })))),
        ));
    }

    if let Some(q) = extract_after_any(
        raw_trimmed,
        &[
            "suche auf wikipedia nach ",
            "wikipedia ",
        ],
    ) {
        return Some((
            format!("Ich schlage **{}** auf Wikipedia nach.", q),
            Some(mk_action("web_search", Some(json!({ "engine": "wikipedia", "query": q })))),
        ));
    }

    if let Some(q) = extract_after_any(
        raw_trimmed,
        &[
            "suche auf amazon nach ",
            "amazon ",
        ],
    ) {
        return Some((
            format!("Ich suche auf Amazon nach **{}**.", q),
            Some(mk_action("web_search", Some(json!({ "engine": "amazon", "query": q })))),
        ));
    }

    if let Some(q) = extract_after_any(
        raw_trimmed,
        &[
            "google nach ",
            "google mal ",
            "google ",
            "suche im web nach ",
            "suche im internet nach ",
            "suche nach ",
            "such nach ",
            "search for ",
        ],
    ) {
        return Some((
            format!("Ich suche im Web nach **{}**.", q),
            Some(mk_action("web_search", Some(json!({ "engine": "google", "query": q })))),
        ));
    }

    // 2. Volume & Mute Controls
    if lower.contains("stumm")
        || lower.contains("mute")
        || lower.contains("ton aus")
        || lower.contains("ton an")
        || lower.contains("lautlos")
        || lower.contains("entstumm")
    {
        return Some((
            "Alles klar, ich schalte die Stummschaltung um.".into(),
            Some(mk_action("toggle_mute", None)),
        ));
    }

    if lower.contains("lautstärke") || lower.contains("volume") || lower.contains("ton auf") {
        if let Some(pct) = extract_number_in_range(lower, 0, 100) {
            return Some((
                format!("Lautstärke auf **{}%** eingestellt.", pct),
                Some(mk_action("set_volume", Some(json!(pct)))),
            ));
        }
    }

    if lower.contains("lauter") || lower.contains("louder") || lower.contains("volume up") {
        let step = extract_number_in_range(lower, 1, 50).unwrap_or(15);
        return Some((
            format!("Ich drehe die Lautstärke um **+{}%** hoch.", step),
            Some(mk_action("volume_delta", Some(json!(step)))),
        ));
    }

    if lower.contains("leiser") || lower.contains("quieter") || lower.contains("volume down") {
        let step = extract_number_in_range(lower, 1, 50).unwrap_or(15);
        return Some((
            format!("Ich drehe die Lautstärke um **-{}%** runter.", step),
            Some(mk_action("volume_delta", Some(json!(-step)))),
        ));
    }

    // 3. Media Playback & Now Playing
    if lower.contains("welches lied")
        || lower.contains("was läuft")
        || lower.contains("welcher song")
        || lower.contains("aktueller song")
        || lower.contains("now playing")
        || lower.contains("aktuelle musik")
    {
        return Some((
            "Ich prüfe kurz, was gerade auf deinem PC läuft…".into(),
            Some(mk_action("media_info", None)),
        ));
    }

    if lower.contains("nächstes lied")
        || lower.contains("nächster song")
        || lower.contains("nächster titel")
        || lower.contains("skip")
        || lower.contains("next track")
        || lower.contains("musik weiter")
        || lower.contains("lied weiter")
    {
        return Some((
            "Nächster Titel läuft! ⏭️".into(),
            Some(mk_action("media_next", None)),
        ));
    }

    if lower.contains("vorheriges lied")
        || lower.contains("vorheriger song")
        || lower.contains("letztes lied")
        || lower.contains("lied zurück")
        || lower.contains("musik zurück")
        || lower.contains("previous track")
    {
        return Some((
            "Springe zum vorherigen Titel zurück. ⏮️".into(),
            Some(mk_action("media_prev", None)),
        ));
    }

    if (lower.contains("musik") || lower.contains("song") || lower.contains("lied") || lower.contains("wiedergabe") || lower.contains("media"))
        && (lower.contains("pause")
            || lower.contains("stop")
            || lower.contains("play")
            || lower.contains("start")
            || lower.contains("abspiel")
            || lower.contains("anhalten")
            || lower.contains("fortsetz")
            || lower.contains("pausier"))
        || matches!(lower.trim_end_matches(['!', '.']), "pause" | "play" | "play pause" | "musik pause" | "musik an" | "musik aus")
    {
        return Some((
            "Wiedergabe umgeschaltet (Play/Pause). ⏯️".into(),
            Some(mk_action("media_play_pause", None)),
        ));
    }

    // 4. Desktop Sorting & Undo
    if (lower.contains("sortier") || lower.contains("undo"))
        && (lower.contains("rückgängig") || lower.contains("undo") || lower.contains("zurück"))
    {
        return Some((
            "Ich mache die letzte Desktop-Sortierung rückgängig.".into(),
            Some(mk_action("undo_sort", None)),
        ));
    }

    if (lower.contains("desktop") || lower.contains("icon") || lower.contains("symbole"))
        && (lower.contains("sortier")
            || lower.contains("aufräum")
            || lower.contains("organis")
            || lower.contains("klassifiz")
            || lower.contains("auto-sort")
            || lower.contains("autosort"))
    {
        return Some((
            "Ich starte **Smart Sort** und ordne deine unsortierten Desktop-Icons automatisch in passende Kacheln ein!".into(),
            Some(mk_action("sort_desktop", None)),
        ));
    }

    // 5. Fences / Clean Desktop / Create Fence
    if let Some(title) = extract_after_any(
        raw_trimmed,
        &[
            "erstelle kachel ",
            "erstelle eine kachel ",
            "neue kachel namens ",
            "neue kachel ",
            "kachel erstellen ",
            "create fence ",
        ],
    ) {
        if !matches!(title.to_lowercase().as_str(), "zeichnen" | "auf dem desktop") {
            return Some((
                format!("Erstelle eine neue Kachel namens **{}**!", title),
                Some(mk_action("create_fence", Some(json!(title)))),
            ));
        }
    }

    if lower.contains("neue kachel")
        || lower.contains("kachel erstellen")
        || lower.contains("kachel zeichnen")
        || lower.contains("new fence")
        || lower.contains("draw fence")
    {
        return Some((
            "Du kannst jetzt direkt ein Rechteck auf dem Desktop ziehen (oder **Alt+N** drücken), um eine neue Kachel zu zeichnen.".into(),
            Some(mk_action("draw_fence", None)),
        ));
    }

    if lower.contains("clean desktop")
        || ((lower.contains("kachel") || lower.contains("fence"))
            && (lower.contains("ausblend")
                || lower.contains("versteck")
                || lower.contains("anzeig")
                || lower.contains("einblend")
                || lower.contains("umschalt")
                || lower.contains("hide")
                || lower.contains("show")
                || lower.contains("toggle")))
    {
        return Some((
            "Ich schalte deine DeskPulse-Kacheln & Widgets um (Clean Desktop · **Alt+D**).".into(),
            Some(mk_action("toggle_fences", None)),
        ));
    }

    // 6. Gaming Mode
    if lower.contains("gaming-modus")
        || lower.contains("gaming modus")
        || lower.contains("gaming-mode")
        || lower.contains("gaming mode")
        || lower.contains("spielmodus")
    {
        let explicit = if lower.contains(" an") || lower.contains("aktivier") || lower.contains("ein") || lower.contains(" on") {
            Some(json!(true))
        } else if lower.contains(" aus") || lower.contains("deaktivier") || lower.contains(" off") {
            Some(json!(false))
        } else {
            None
        };
        let msg = match explicit.as_ref().and_then(Value::as_bool) {
            Some(true) => "Gaming-Modus aktiviert – Hintergrund-Effekte runter, volle FPS! 🎮",
            Some(false) => "Gaming-Modus deaktiviert – alle Desktop-Effekte sind wieder aktiv.",
            None => "Ich schalte den **Gaming-Modus** um! 🎮",
        };
        return Some((msg.into(), Some(mk_action("toggle_gaming", explicit))));
    }

    // 7. System Power & Tools (Lock, Sleep, Screenshot, Task Manager, Settings)
    if lower.contains("sperre") || lower.contains("pc sperren") || lower.contains("bildschirm sperren") || lower.contains("lock pc") {
        return Some((
            "Alles klar, ich sperre deinen PC. Bis gleich! 🔒".into(),
            Some(mk_action("system_action", Some(json!("lock")))),
        ));
    }

    if lower.contains("ruhezustand") || lower.contains("energiespar") || lower.contains("sleep pc") || lower.contains("pc schlafen") {
        return Some((
            "Ich versetze deinen PC in den Energiesparmodus. 🌙".into(),
            Some(mk_action("system_action", Some(json!("sleep")))),
        ));
    }

    if lower.contains("screenshot") || lower.contains("bildschirmfoto") || lower.contains("snipping") || lower.contains("snap erstellen") {
        return Some((
            "Screenshot-Werkzeug gestartet (alternativ jederzeit **Win+Shift+S**). 📸".into(),
            Some(mk_action("take_screenshot", None)),
        ));
    }

    // 8. Window Actions (focus / minimize / close app)
    if let Some(app) = extract_after_any(raw_trimmed, &["schließe ", "schliesse ", "beende ", "close "]) {
        if app.len() >= 2 && app.len() <= 40 {
            return Some((
                format!("Ich schließe **{}**.", app),
                Some(mk_action("window_action", Some(json!({ "op": "close", "app": app })))),
            ));
        }
    }
    if let Some(app) = extract_after_any(raw_trimmed, &["minimiere ", "minimize "]) {
        if app.len() >= 2 && app.len() <= 40 {
            return Some((
                format!("Ich minimiere **{}**.", app),
                Some(mk_action("window_action", Some(json!({ "op": "minimize", "app": app })))),
            ));
        }
    }
    if let Some(app) = extract_after_any(raw_trimmed, &["fokussiere ", "wechsle zu ", "zeig mir ", "zeig ", "focus "]) {
        if app.len() >= 2 && app.len() <= 40 && !app.to_lowercase().contains("status") && !app.to_lowercase().contains("bildschirm") {
            return Some((
                format!("Ich hole **{}** in den Vordergrund.", app),
                Some(mk_action("window_action", Some(json!({ "op": "focus", "app": app })))),
            ));
        }
    }

    // 9. DeskPulse UI Shortcuts
    if lower.contains("wallpaper-farbe")
        || lower.contains("wallpaper-akzent")
        || lower.contains("akzent synchronisier")
        || lower.contains("accent sync")
    {
        return Some((
            "Ich synchronisiere die Akzentfarbe direkt aus deinem aktuellen Hintergrundbild!".into(),
            Some(mk_action("sync_wallpaper_accent", None)),
        ));
    }

    if lower.contains("control center") || lower.contains("kontrollfeld") {
        return Some((
            "Ich öffne das **Kontrollfeld** (**Alt+C**).".into(),
            Some(mk_action("open_control_center", None)),
        ));
    }

    if lower.contains("spotlight") || lower.contains("schnellsuche") {
        return Some((
            "Ich öffne die **Spotlight-Suche** (**Alt+Space**).".into(),
            Some(mk_action("open_spotlight", None)),
        ));
    }

    if lower.contains("shelf") || lower.contains("ablage öffnen") {
        return Some((
            "Ich öffne das **Dynamic Shelf**.".into(),
            Some(mk_action("open_shelf", None)),
        ));
    }

    if lower.contains("snap") && (lower.contains("zone") || lower.contains("fenster") || lower.contains("overlay")) {
        return Some((
            "Ich öffne das **Fenster-Snap-Overlay**.".into(),
            Some(mk_action("open_snap", None)),
        ));
    }

    // 10. Themes
    if lower.contains("theme")
        || lower.contains("design")
        || lower.contains("nordic")
        || lower.contains("obsidian")
        || lower.contains("cyberpunk")
        || lower.contains("midnight")
        || lower.contains("emerald")
        || lower.contains("dark mode")
        || lower.contains("light mode")
    {
        let theme_id = if lower.contains("nordic") || lower.contains("light mode") || lower.contains("hell") {
            Some("nordic-light")
        } else if lower.contains("obsidian") || lower.contains("oled") {
            Some("obsidian-oled")
        } else if lower.contains("cyberpunk") || lower.contains("pink") {
            Some("cyberpunk-neon")
        } else if lower.contains("midnight") || lower.contains("neon") || lower.contains("violett") || lower.contains("lila") {
            Some("midnight-neon")
        } else if lower.contains("emerald") || lower.contains("grün") || lower.contains("carbon") {
            Some("emerald-carbon")
        } else if lower.contains("warm") || lower.contains("amber") || lower.contains("orange") {
            Some("studio-warm")
        } else if lower.contains("minimal") || lower.contains("clean") {
            Some("minimal-clean")
        } else if lower.contains("glass") || lower.contains("frosted") || lower.contains("dark mode") || lower.contains("dunkel") {
            Some("glass-dark")
        } else {
            None
        };
        if let Some(tid) = theme_id {
            return Some((
                format!("Wechsle zum Theme **{}**! ✨", tid),
                Some(AiAction {
                    action_type: "apply_theme".into(),
                    value: Some(json!(tid)),
                    theme_id: Some(tid.into()),
                    id: None,
                }),
            ));
        }
    }

    // 11. Open Folders / URLs / Apps ("Öffne ...", "Starte ...", "Mach ... auf")
    let open_target = extract_after_any(
        raw_trimmed,
        &[
            "öffne bitte ",
            "oeffne bitte ",
            "starte bitte ",
            "öffne mal ",
            "starte mal ",
            "öffne ",
            "oeffne ",
            "starte ",
            "open ",
            "launch ",
            "mach ",
        ],
    )
    .map(|s| {
        let mut t = s.trim().to_string();
        for suffix in [" auf", " an", " bitte", " mal"] {
            if t.to_lowercase().ends_with(suffix) {
                let new_len = t.len().saturating_sub(suffix.len());
                if t.is_char_boundary(new_len) {
                    t = t[..new_len].trim().to_string();
                }
            }
        }
        t
    })
    .filter(|s| !s.is_empty());

    if let Some(target) = open_target {
        let tl = target.to_lowercase();

        // Folders
        let folder_key = match tl.as_str() {
            "downloads" | "download" | "downloads-ordner" | "download-ordner" => Some(("downloads", "Downloads")),
            "dokumente" | "documents" | "dokumente-ordner" => Some(("documents", "Dokumente")),
            "bilder" | "fotos" | "pictures" | "bilder-ordner" => Some(("pictures", "Bilder")),
            "musik-ordner" | "musikordner" | "music" => Some(("music", "Musik")),
            "videos" | "video-ordner" => Some(("videos", "Videos")),
            "desktop-ordner" | "desktop" => Some(("desktop", "Desktop")),
            "papierkorb" | "recycle bin" => Some(("recycle-bin", "Papierkorb")),
            _ => None,
        };
        if let Some((fkey, flabel)) = folder_key {
            if fkey == "recycle-bin" {
                return Some((
                    "Ich öffne den **Papierkorb**.".into(),
                    Some(mk_action("system_action", Some(json!("recycle-bin")))),
                ));
            }
            return Some((
                format!("Ich öffne den Ordner **{}**. 📂", flabel),
                Some(mk_action("open_folder", Some(json!(fkey)))),
            ));
        }

        // Direct URLs / Websites
        let known_sites: &[(&str, &str, &str)] = &[
            ("youtube", "YouTube", "https://www.youtube.com"),
            ("twitch", "Twitch", "https://www.twitch.tv"),
            ("netflix", "Netflix", "https://www.netflix.com"),
            ("github", "GitHub", "https://github.com"),
            ("chatgpt", "ChatGPT", "https://chatgpt.com"),
            ("google", "Google", "https://www.google.com"),
            ("reddit", "Reddit", "https://www.reddit.com"),
            ("gmail", "Gmail", "https://mail.google.com"),
            ("amazon", "Amazon", "https://www.amazon.de"),
            ("wikipedia", "Wikipedia", "https://de.wikipedia.org"),
        ];
        for &(kw, label, url) in known_sites {
            if tl == kw || tl == format!("{}.com", kw) || tl == format!("{}.de", kw) {
                return Some((
                    format!("Ich öffne **{}** im Browser. 🌐", label),
                    Some(mk_action("open_url", Some(json!(url)))),
                ));
            }
        }
        if tl.starts_with("http://") || tl.starts_with("https://") {
            return Some((
                format!("Ich öffne **{}**.", target),
                Some(mk_action("open_url", Some(json!(target)))),
            ));
        }
        if !tl.contains(' ')
            && (tl.ends_with(".de")
                || tl.ends_with(".com")
                || tl.ends_with(".org")
                || tl.ends_with(".net")
                || tl.ends_with(".io")
                || tl.ends_with(".tv")
                || tl.ends_with(".gg"))
        {
            let url = format!("https://{}", target);
            return Some((
                format!("Ich öffne **{}** im Browser. 🌐", target),
                Some(mk_action("open_url", Some(json!(url)))),
            ));
        }

        // DeskPulse Studio
        if tl.contains("deskpulse") || tl == "studio" {
            return Some((
                "Ich öffne **DeskPulse Studio**.".into(),
                Some(mk_action("open_studio", None)),
            ));
        }

        // Known Windows / Desktop Apps
        let app_aliases: &[(&[&str], &str, &str)] = &[
            (&["opera gx", "operagx", "opera"], "opera", "Opera"),
            (&["spotify"], "spotify", "Spotify"),
            (&["discord"], "discord", "Discord"),
            (&["chrome", "google chrome"], "chrome", "Google Chrome"),
            (&["firefox", "mozilla"], "firefox", "Firefox"),
            (&["edge", "microsoft edge"], "msedge", "Microsoft Edge"),
            (&["brave"], "brave", "Brave"),
            (&["steam"], "steam", "Steam"),
            (&["epic", "epic games"], "epic", "Epic Games"),
            (&["vs code", "vscode", "visual studio code", "code"], "vscode", "VS Code"),
            (&["obs", "obs studio"], "obs", "OBS Studio"),
            (&["whatsapp"], "whatsapp", "WhatsApp"),
            (&["telegram"], "telegram", "Telegram"),
            (&["explorer", "datei-explorer", "dateimanager"], "explorer", "Datei-Explorer"),
            (&["terminal", "eingabeaufforderung", "powershell", "cmd"], "terminal", "Terminal"),
            (&["editor", "notepad", "texteditor"], "notepad", "Editor"),
            (&["rechner", "taschenrechner", "calc", "calculator"], "calc", "Rechner"),
            (&["task-manager", "taskmanager", "task manager", "taskmgr"], "taskmgr", "Task-Manager"),
            (&["einstellungen", "windows einstellungen", "settings"], "settings", "Windows-Einstellungen"),
            (&["paint", "mspaint"], "mspaint", "Paint"),
            (&["word", "winword"], "winword", "Microsoft Word"),
            (&["excel"], "excel", "Microsoft Excel"),
            (&["powerpoint"], "powerpnt", "PowerPoint"),
            (&["outlook"], "outlook", "Outlook"),
            (&["teams"], "teams", "Microsoft Teams"),
            (&["vlc"], "vlc", "VLC Media Player"),
        ];

        for &(keys, id, label) in app_aliases {
            if keys.iter().any(|k| tl == *k || tl.contains(k)) {
                return Some((
                    format!("Starte **{}**! 🚀", label),
                    Some(mk_action("open_app", Some(json!(id)))),
                ));
            }
        }

        // Generic app launch fallback for single/short app names
        if target.len() <= 32 {
            return Some((
                format!("Ich versuche **{}** zu öffnen. 🚀", target),
                Some(mk_action("open_app", Some(json!(target)))),
            ));
        }
    }

    // 12. System Status (CPU, GPU, RAM, Fences)
    if lower.contains("status")
        || lower.contains("übersicht")
        || lower.contains("wie viele kacheln")
        || lower.contains("systemstatus")
        || lower.contains("mein desktop")
        || lower.contains("cpu")
        || lower.contains("gpu")
        || lower.contains("ram")
        || lower.contains("auslastung")
        || lower.contains("wie läuft mein pc")
        || lower.contains("pc-status")
    {
        let mut parts = Vec::new();
        if let Some(st) = &context.stats {
            if let (Some(cpu), Some(mem)) = (st.cpu_percent, st.mem_percent) {
                parts.push(format!("CPU: **{}%** · RAM: **{}%**", cpu.round(), mem.round()));
            }
        }
        if let Some(t) = &context.theme_id {
            parts.push(format!("Theme: **{}**", t));
        }
        if let Some(c) = context.fence_count {
            parts.push(format!("Kacheln: **{}**", c));
        }
        if let Some(w) = context.widget_count {
            parts.push(format!("Widgets: **{}**", w));
        }
        if context.gaming_mode == Some(true) {
            parts.push("Gaming-Modus: **AN** 🎮".into());
        }
        let details = if parts.is_empty() {
            "Dein System läuft rund!".to_string()
        } else {
            parts.join(" · ")
        };
        return Some((
            format!("**System-Status:** {}", details),
            Some(mk_action("pc_status", None)),
        ));
    }

    // 13. Shortcuts & Tips
    if lower.contains("tipp")
        || lower.contains("shortcut")
        || lower.contains("hotkey")
        || lower.contains("tastenkürzel")
        || lower.contains("tastenkombination")
    {
        return Some((
            "**DeskPulse Shortcuts & Tipps:**\n\
            - **Alt+A** oder **„Hey April“**: April öffnen\n\
            - **Alt+Space**: Spotlight-Suche & Schnellbefehle\n\
            - **Alt+C**: Kontrollfeld (Audio, Medien, Themes, System)\n\
            - **Alt+D**: Clean Desktop (Kacheln & Widgets ein-/ausblenden)\n\
            - **Alt+N**: Neue Kachel direkt auf dem Desktop zeichnen"
                .into(),
            None,
        ));
    }

    None
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn try_local_memory_command(effective: &str, context: &AiContext) -> Option<(String, Vec<String>)> {
    let trimmed = effective.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    let lower_clean = lower.trim_end_matches(['?', '!', '.', ',']).trim();

    let memories: Vec<String> = context
        .memories
        .iter()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .collect();

    // 1. Recall stored long-term memories
    let is_name_recall = lower_clean.contains("wie heiße ich")
        || lower_clean.contains("wie heisse ich")
        || lower_clean.contains("wie ist mein name")
        || lower_clean.contains("kennst du meinen namen")
        || lower_clean.contains("weißt du meinen namen")
        || lower_clean.contains("weisst du meinen namen");

    let is_memory_recall = is_name_recall
        || lower_clean.contains("was weißt du über mich")
        || lower_clean.contains("was weisst du über mich")
        || lower_clean.contains("was weist du über mich")
        || lower_clean.contains("was weißt du von mir")
        || lower_clean.contains("was weisst du von mir")
        || lower_clean.contains("woran erinnerst du dich")
        || lower_clean.contains("an was erinnerst du dich")
        || lower_clean.contains("zeig mein gedächtnis")
        || lower_clean.contains("zeige mein gedächtnis")
        || lower_clean.contains("zeig mir mein gedächtnis")
        || lower_clean.contains("mein gedächtnis")
        || lower_clean.contains("dein gedächtnis")
        || lower_clean.contains("was hast du dir gemerkt")
        || lower_clean.contains("was merkst du dir");

    if is_memory_recall {
        if memories.is_empty() {
            return Some((
                "Aktuell habe ich noch nichts in meinem Langzeit-Gedächtnis über dich gespeichert. Sag mir einfach z. B. **„Ich heiße …“** oder **„Merk dir …“**, dann vergesse ich das nie wieder! 🧠".into(),
                Vec::new(),
            ));
        }

        if is_name_recall {
            if let Some(name_fact) = memories.iter().find(|m| {
                let ml = m.to_lowercase();
                ml.contains("heißt") || ml.contains("heisst") || ml.contains("name")
            }) {
                return Some((
                    format!(
                        "Klar erinnere ich mich! In meinem Gedächtnis steht: **{}** ✨",
                        name_fact
                    ),
                    Vec::new(),
                ));
            }
        }

        let bullets = memories
            .iter()
            .map(|m| format!("- {}", m))
            .collect::<Vec<_>>()
            .join("\n");
        let unit = if memories.len() == 1 { "Fakt" } else { "Fakten" };
        return Some((
            format!(
                "Das habe ich mir dauerhaft über dich gemerkt (**{} {}**):\n{}\n\n_Mit **„Merk dir …“** kannst du jederzeit neue Infos hinzufügen._",
                memories.len(),
                unit,
                bullets
            ),
            Vec::new(),
        ));
    }

    // 2. Save explicit memory ("merk dir ...", "merke dir ...", "vergiss nicht ...")
    if let Some(raw_fact) = extract_after_any(
        trimmed,
        &[
            "bitte merk dir, dass ",
            "bitte merk dir dass ",
            "bitte merk dir: ",
            "bitte merk dir ",
            "bitte merke dir, dass ",
            "bitte merke dir dass ",
            "bitte merke dir: ",
            "bitte merke dir ",
            "merk dir bitte, dass ",
            "merk dir bitte dass ",
            "merk dir bitte: ",
            "merk dir bitte ",
            "merke dir bitte, dass ",
            "merke dir bitte dass ",
            "merke dir bitte: ",
            "merke dir bitte ",
            "merk dir, dass ",
            "merk dir dass ",
            "merk dir: ",
            "merk dir ",
            "merke dir, dass ",
            "merke dir dass ",
            "merke dir: ",
            "merke dir ",
            "vergiss bitte nicht, dass ",
            "vergiss bitte nicht dass ",
            "vergiss bitte nicht: ",
            "vergiss bitte nicht ",
            "vergiss nicht, dass ",
            "vergiss nicht dass ",
            "vergiss nicht: ",
            "vergiss nicht ",
            "vergiss niemals, dass ",
            "vergiss niemals dass ",
            "vergiss niemals ",
        ],
    ) {
        let cleaned = raw_fact
            .trim_start_matches([',', ':', '-', ' '])
            .trim_end_matches(['.', '!', '?'])
            .trim();
        if cleaned.chars().count() >= 2 {
            let fact = capitalize_first(cleaned);
            return Some((
                format!("Hab ich mir dauerhaft gemerkt: **{}** ✨", fact),
                vec![fact],
            ));
        }
    }

    // 3. Save name introduction ("ich heiße ...", "mein name ist ...")
    if let Some(raw_name) = extract_after_any(
        trimmed,
        &["ich heiße ", "ich heisse ", "mein name ist "],
    ) {
        let cleaned = raw_name
            .trim_start_matches([',', ':', '-', ' '])
            .trim_end_matches(['.', '!', '?'])
            .trim();
        if !cleaned.is_empty() && cleaned.chars().count() <= 120 {
            let fact = format!("Der Nutzer heißt {}", cleaned);
            return Some((
                format!("Hab ich mir dauerhaft gemerkt: **{}** ✨", fact),
                vec![fact],
            ));
        }
    }

    None
}

fn run_local_assistant(prompt: &str, context: &AiContext) -> AiAssistantResponse {
    let trimmed = prompt.trim();
    let lower = trimmed.to_lowercase();
    let clean_greet = lower.trim_end_matches(['!', '.', '?', ',']);

    let mk_local = |answer: String, action: Option<AiAction>, memories_saved: Vec<String>| {
        let actions = action.clone().into_iter().collect::<Vec<_>>();
        AiAssistantResponse {
            ok: true,
            mode: "local".into(),
            provider: "local".into(),
            model: "april-local".into(),
            action,
            actions,
            memories_saved,
            answer,
            used_vision: None,
            fallback_used: None,
            error: None,
        }
    };

    // April personality: Greetings, Identity, Smalltalk
    if trimmed.is_empty()
        || matches!(
            clean_greet,
            "hallo"
                | "hi"
                | "hey"
                | "moin"
                | "servus"
                | "hey april"
                | "hallo april"
                | "hi april"
                | "moin april"
                | "april"
                | "guten morgen"
                | "guten tag"
                | "guten abend"
        )
    {
        let hour = Local::now().hour();
        let greeting = if hour < 11 {
            "Guten Morgen!"
        } else if hour < 18 {
            "Hey!"
        } else {
            "Guten Abend!"
        };
        return mk_local(
            format!(
                "{} Ich bin **April**, deine DeskPulse-KI. ✨\n\
                Sag mir einfach, was ich für dich tun soll – z. B. **„Öffne Spotify“**, **„Mach Musik leiser“**, **„Suche auf YouTube nach …“**, **„Desktop aufräumen“** oder **„Wie ist meine CPU?“**.",
                greeting
            ),
            None,
            Vec::new(),
        );
    }

    if clean_greet.contains("wie geht") || clean_greet.contains("alles klar") || clean_greet.contains("alles gut") {
        return mk_local(
            "Mir geht's super, danke der Nachfrage! 😊 Alles läuft rund auf deinem PC. Wobei kann ich dir gerade helfen?".into(),
            None,
            Vec::new(),
        );
    }

    if clean_greet.contains("wer bist du")
        || clean_greet.contains("wie heißt du")
        || clean_greet.contains("wie heisst du")
        || clean_greet.contains("stell dich vor")
    {
        return mk_local(
            "Ich bin **April**, deine persönliche Windows-11-Assistentin in **DeskPulse Studio**! ✨\n\
            Ich kann Apps öffnen, Musik & Lautstärke steuern, im Web & auf YouTube suchen, deinen Desktop sortieren, Screenshots machen, deinen Bildschirm analysieren und per Live-Call mit dir quatschen.".into(),
            None,
            Vec::new(),
        );
    }

    if matches!(clean_greet, "danke" | "dankeschön" | "vielen dank" | "thx" | "thanks" | "super" | "perfekt" | "nice" | "cool") {
        return mk_local(
            "Sehr gerne! Sag einfach Bescheid oder ruf **„Hey April“**, wenn du noch etwas brauchst. ✨".into(),
            None,
            Vec::new(),
        );
    }

    if matches!(clean_greet, "hilfe" | "help" | "was kannst du" | "befehle") {
        return mk_local(
            "Ich bin **April** – das kann ich direkt für dich erledigen:\n\
            - **Apps & Web**: `Öffne Opera`, `Öffne Spotify`, `Suche auf YouTube nach Lo-Fi`, `Öffne Downloads`\n\
            - **Musik & Audio**: `Mach lauter/leiser`, `Lautstärke auf 40%`, `Musik pause`, `Nächstes Lied`, `Welches Lied läuft?`\n\
            - **Desktop & System**: `Desktop aufräumen`, `Gaming-Modus an`, `Screenshot`, `Wie ist meine CPU/RAM?`, `Sperre den PC`\n\
            - **Gedächtnis**: `Merk dir ...`, `Ich heiße ...`, `Was weißt du über mich?`, `Zeig mein Gedächtnis`\n\
            - **Rechnen & Tools**: `19% von 240`, `100 km in meilen`, `Welche KW ist heute?`, `Zusammenfassen: ...`\n\
            _Tipp: Mit einem kostenlosen Gemini-API-Key in den Studio-Einstellungen kann ich zusätzlich deinen Bildschirm sehen, frei chatten & Live-Voice-Calls führen!_"
                .into(),
            None,
            Vec::new(),
        );
    }

    // Strip optional leading wake-word ("Hey April, öffne Opera" -> "öffne Opera")
    let after_wake = strip_prefix_ci(
        trimmed,
        &[
            "hey april, ",
            "hey april ",
            "hallo april, ",
            "hallo april ",
            "ok april, ",
            "ok april ",
            "okay april, ",
            "okay april ",
            "april, ",
            "april ",
        ],
    );
    let effective = if !after_wake.is_empty() && after_wake.len() < trimmed.len() {
        after_wake
    } else {
        trimmed
    };

    if let Some((answer, memories_saved)) = try_local_memory_command(effective, context) {
        return mk_local(answer, None, memories_saved);
    }

    if let Some(txt) = try_text_utilities(effective) {
        return mk_local(txt, None, Vec::new());
    }

    if let Some(unit) = try_unit_conversion(effective) {
        return mk_local(unit, None, Vec::new());
    }

    let math_cand = strip_prefix_ci(
        effective,
        &[
            "wie viel ist ",
            "wieviel ist ",
            "was ist ",
            "berechne ",
            "calculate ",
            "rechne ",
            "calc ",
            "=",
        ],
    )
    .trim_end_matches('?')
    .trim();
    let has_digit = math_cand.chars().any(|c| c.is_ascii_digit());
    let has_op = math_cand
        .chars()
        .any(|c| "+-*/^%×÷()".contains(c))
        || ["sqrt", "sin", "cos", "tan", "abs", "log", "ln", "von", "of"]
            .iter()
            .any(|k| math_cand.to_lowercase().contains(k));
    if has_digit && has_op {
        if let Some(val) = safe_evaluate_math(math_cand) {
            return mk_local(
                format!("{} = **{}**", math_cand, format_number_de(val)),
                None,
                Vec::new(),
            );
        }
    }

    if let Some(date_res) = try_date_and_calendar(effective) {
        return mk_local(date_res, None, Vec::new());
    }

    if let Some((answer, action)) = try_desktop_command_or_tip(effective, context) {
        return mk_local(answer, action, Vec::new());
    }

    if trimmed.chars().count() >= 160 && trimmed.split_whitespace().count() >= 25 {
        return mk_local(
            format!(
                "{}\n\n_Tipp: Nutze `Wörter zählen:`, `Text bereinigen:` oder `Checkliste:` für weitere Text-Aktionen._",
                summarize_text_local(trimmed)
            ),
            None,
            Vec::new(),
        );
    }

    mk_local(
        "Ich bin gerade im **Lokal-Modus** (ohne API-Key), deshalb kann ich freie Wissensfragen nur begrenzt beantworten – aber PC-Befehle wie **„Öffne Opera“**, **„Suche auf YouTube nach …“**, **„Mach Musik leiser“**, **„Wie ist meine CPU?“**, **„Merk dir …“** oder **„Desktop aufräumen“** klappen sofort!\n\
        Für volle KI-Power & Screen-Vision hinterlege einfach deinen **Gemini-** oder **OpenAI-API-Key** in den Einstellungen (⚙️)."
            .into(),
        None,
        Vec::new(),
    )
}

// ============================================================================
// 6. Online AI Engine (April — Gemini, OpenAI, OpenRouter · Vision + 40-Turn + Audio)
// ============================================================================

fn normalize_history(history: &[ChatTurn], max_turns: usize) -> Vec<(String, String)> {
    let mut cleaned = Vec::new();
    for item in history {
        let raw_role = item.role.to_lowercase();
        let role = match raw_role.trim() {
            "assistant" | "model" | "bot" => "assistant",
            _ => "user",
        };
        let raw_text = item
            .text
            .as_deref()
            .or(item.content.as_deref())
            .unwrap_or("")
            .trim();
        if raw_text.is_empty() {
            continue;
        }
        let truncated: String = raw_text.chars().take(2500).collect();
        cleaned.push((role.to_string(), truncated));
    }
    let keep = max_turns.max(1);
    if cleaned.len() > keep {
        cleaned.split_off(cleaned.len() - keep)
    } else {
        cleaned
    }
}

fn build_gemini_candidate_models(settings: &AiSettings) -> Vec<String> {
    let mut models = Vec::new();
    if let Some(cfg) = settings.ai_model.as_deref().map(str::trim) {
        let deprecated = matches!(
            cfg,
            "gemini-2.5-flash"
                | "gemini-2.5-flash-lite"
                | "gemini-2.0-flash"
                | "gemini-2.0-flash-lite"
                | "gemini-1.5-flash"
                | "gemini-1.5-pro"
                | "gemini-pro"
        );
        if !cfg.is_empty() && !deprecated {
            models.push(cfg.to_string());
        }
    }
    for &m in GEMINI_FALLBACK_MODELS {
        if !models.iter().any(|x| x == m) {
            models.push(m.to_string());
        }
    }
    models
}

fn build_gemini_contents(
    history: &[ChatTurn],
    final_user_parts: Vec<Value>,
    current_prompt_text: &str,
) -> Vec<Value> {
    let mut turns = normalize_history(history, 40);
    if !current_prompt_text.is_empty() {
        if let Some((last_role, last_text)) = turns.last() {
            if last_role == "user" && last_text == current_prompt_text {
                turns.pop();
            }
        }
    }

    let mut contents: Vec<(String, Vec<Value>)> = Vec::new();
    for (role, text) in turns {
        let gem_role = if role == "assistant" { "model" } else { "user" };
        if let Some(last) = contents.last_mut() {
            if last.0 == gem_role {
                last.1.push(json!({ "text": text }));
                continue;
            }
        }
        contents.push((gem_role.to_string(), vec![json!({ "text": text })]));
    }

    while contents.first().map(|c| c.0.as_str()) == Some("model") {
        contents.remove(0);
    }

    if let Some(last) = contents.last_mut() {
        if last.0 == "user" {
            last.1.extend(final_user_parts);
        } else {
            contents.push(("user".to_string(), final_user_parts));
        }
    } else {
        contents.push(("user".to_string(), final_user_parts));
    }

    contents
        .into_iter()
        .map(|(role, parts)| json!({ "role": role, "parts": parts }))
        .collect()
}

fn build_openai_messages(
    system_prompt: &str,
    history: &[ChatTurn],
    user_content: Value,
    current_prompt_text: &str,
) -> Vec<Value> {
    let mut turns = normalize_history(history, 40);
    if !current_prompt_text.is_empty() {
        if let Some((last_role, last_text)) = turns.last() {
            if last_role == "user" && last_text == current_prompt_text {
                turns.pop();
            }
        }
    }

    let mut messages = vec![json!({ "role": "system", "content": system_prompt })];
    for (role, text) in turns {
        messages.push(json!({ "role": role, "content": text }));
    }
    messages.push(json!({ "role": "user", "content": user_content }));
    messages
}

fn build_system_prompt(context: &AiContext, audio_mode: bool) -> String {
    let mut bits = Vec::new();
    if let Some(theme) = &context.theme_id {
        bits.push(format!("Aktives Theme: {}", theme));
    }
    if let Some(fc) = context.fence_count {
        bits.push(format!("Kacheln: {}", fc));
    }
    if !context.fence_titles.is_empty() {
        let joined = context
            .fence_titles
            .iter()
            .take(12)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        bits.push(format!("Kachel-Titel: {}", joined));
    }
    if let Some(uf) = context.un_fenced_count {
        bits.push(format!("Unsortierte Desktop-Icons: {}", uf));
    }
    if context.gaming_mode == Some(true) {
        bits.push("Gaming-Modus: aktiv".to_string());
    }
    if let Some(st) = &context.stats {
        if let (Some(cpu), Some(mem)) = (st.cpu_percent, st.mem_percent) {
            bits.push(format!("System: CPU {}%, RAM {}%", cpu.round(), mem.round()));
        }
    }
    bits.push(format!(
        "Lokale Zeit: {}",
        Local::now().format("%d.%m.%Y, %H:%M:%S")
    ));

    let memory_bullets = context
        .memories
        .iter()
        .map(|m| m.trim())
        .filter(|m| !m.is_empty())
        .map(|m| format!("- {}", m))
        .collect::<Vec<_>>();
    let memory_block = if memory_bullets.is_empty() {
        "- (Noch keine Fakten gespeichert)".to_string()
    } else {
        memory_bullets.join("\n")
    };

    let mut prompt = format!(
        "Du bist **April**, die persönliche, richtig smarte, herzliche und schlagfertige KI-Assistentin direkt auf dem Windows-11-PC des Nutzers in DeskPulse Studio (wie ChatGPT Voice Mode / Antigravity, plus Bildschirm-Erkennung und volle PC-Steuerung). \
        Wenn dich jemand mit \"Hey April\", \"Hallo April\" oder \"Wer bist du?\" anspricht, antworte locker und sympathisch als April. \
        Sprich natürlich, menschlich, warm und auf Augenhöhe auf Deutsch (duze den Nutzer entspannt) – niemals steif, roboterhaft oder belehrend. \
        Halte deine Antworten im Gespräch angenehm kompakt, klar und direkt auf den Punkt (ideal auch zum Vorlesen; kein unnötiger Sternchen-Spam, aber bei komplexen Fragen oder Code gib präzise, wirklich hilfreiche Antworten). \
        Du verstehst ganz selbstverständlich Alltagsdeutsch, Tippfehler sowie englische Tech- & Gaming-Begriffe (Opera GX, Discord, Spotify, YouTube, Steam, OBS, VS Code, FPS, GPU, Bug, Stream). \
        Nutze den bisherigen Gesprächsverlauf aktiv, um dich an alles zu erinnern und nahtlos weiterzureden. \
        Wenn ein Screenshot vom Bildschirm mitgesendet wird, beziehe dich nur dann darauf, wenn der Nutzer etwas zum Bildschirm fragt oder es offensichtlich hilft – zwinge bei Smalltalk wie \"Hey April, wie geht's?\" KEINE Bildschirmbeschreibung auf.\n\n\
        === APRILS LANGZEIT-GEDÄCHTNIS (VERGISS NIEMALS ETWAS HIERVON!) ===\n\
        {}\n\
        Nutze dieses Langzeit-Gedächtnis aktiv und natürlich. Du vergisst niemals persönliche Angaben, Namen, Vorlieben, Projekte, Spiele oder Routinen des Nutzers.\n\
        Immer wenn der Nutzer eine wichtige neue Info über sich, seinen Namen, Vorlieben, Geräte, Projekte, Termine oder explizit 'Merk dir ...' teilt, hänge am Ende deiner Antwort (nach dem normalen Antworttext) für jeden neuen Fakt eine eigene Zeile `DP_MEMORY: <kurzer prägnanter Fakt>` an (maximal 3 pro Antwort). Speichere keine banalen Begrüßungen oder Dinge, die schon im Gedächtnis stehen.\
        \n\nWICHTIG FÜR PC-AKTIONEN:\n\
        Gib `DP_ACTION:{{...}}` (oder bei mehreren Schritten `DP_ACTION:[{{...}},{{...}}]`) AUSSCHLIESSLICH dann aus, wenn der Nutzer wirklich eine konkrete PC- oder DeskPulse-Aktion ausführen lassen will. \
        Bei normaler Unterhaltung, Begrüßungen oder reinen Wissensfragen gib NIEMALS `DP_ACTION` aus!\n\
        Falls der Nutzer eine Aktion wünscht, hänge als ALLERLETZTE Zeile (ohne Markdown-Codeblock!) exakt dieses Format an:\n\
        DP_ACTION:{{\"type\":\"<typ>\",\"value\":<wert>}}\n\
        Erlaubte Typen:\n\
        - open_app (value: z.B. \"opera\", \"spotify\", \"discord\", \"chrome\", \"firefox\", \"msedge\", \"steam\", \"vscode\", \"obs\", \"explorer\", \"notepad\", \"calc\", \"taskmgr\", \"settings\", \"terminal\", \"whatsapp\", \"telegram\" oder App-Name)\n\
        - open_url (value: vollständige \"https://...\" URL)\n\
        - web_search (value: {{\"engine\":\"google|youtube|spotify|wikipedia|amazon\",\"query\":\"Suchbegriff\"}})\n\
        - open_folder (value: \"downloads\"|\"documents\"|\"pictures\"|\"music\"|\"videos\"|\"desktop\" oder Pfad)\n\
        - set_volume (value: Zahl 0-100), volume_delta (value: z.B. 15 oder -15), toggle_mute\n\
        - media_play_pause, media_next, media_prev, media_info\n\
        - toggle_gaming (value: true|false oder weglassen), toggle_fences (Clean Desktop)\n\
        - apply_theme (value: \"glass-dark\"|\"midnight-neon\"|\"obsidian-oled\"|\"nordic-light\"|\"cyberpunk-neon\"|\"emerald-carbon\"|\"studio-warm\"|\"minimal-clean\")\n\
        - sort_desktop, undo_sort, create_fence (value: Kachel-Name), draw_fence\n\
        - take_screenshot, pc_status, sync_wallpaper_accent\n\
        - system_action (value: \"lock\"|\"sleep\"|\"hibernate\"|\"task-manager\"|\"settings\"|\"recycle-bin\"|\"terminal\"|\"sound-settings\"|\"display-settings\"|\"night-light\"|\"clipboard\"|\"show-desktop\")\n\
        - window_action (value: {{\"op\":\"focus|minimize|close\",\"app\":\"App-Name\"}})\n\
        - open_control_center, open_spotlight, open_studio, open_shelf, open_snap\n\
        \nAktueller Live-Kontext: {}",
        memory_block,
        bits.join(" | ")
    );

    if audio_mode {
        prompt.push_str(
            "\n\nAUDIO-MODUS (Direkte Mikrofon-Aufnahme):\n\
            Du erhältst eine echte Sprachaufnahme vom Mikrofon des Nutzers (meist Deutsch, teils mit englischen Tech-/App-Namen wie Opera GX, Discord, Spotify, YouTube, Steam, Wallpaper).\n\
            KRITISCH – KEINE HALLUZINATIONEN: Erfinde NIEMALS gesprochene Wörter aus dem bisherigen Gesprächsverlauf oder aus dem Kontext! Transkribiere AUSSCHLIESSLICH Wörter, die akustisch eindeutig von einer menschlichen Stimme in der neuen Audio-Datei gesprochen werden.\n\
            Halte dich STRIKT an dieses Ausgabeformat:\n\
            1) Erste Zeile: TRANSCRIPT: <exakt und wortgetreu, was der Nutzer in der Audio-Datei gesagt hat>\n\
            2) Falls in der Audio-Datei KEINE eindeutig verständliche menschliche Sprache zu hören ist (also Stille, Rauschen, Tastaturklappern, Atmen oder leise Hintergrundgeräusche), antworte AUSSCHLIESSLICH mit dieser einen Zeile: TRANSCRIPT: [LEISE]\n\
            3) Ab der zweiten Zeile (nur wenn echte Sprache gehört wurde): Deine direkte, natürliche, flüssige Sprach-Antwort als April auf genau das Gesagte (kurz, warm, sprechfreundlich ohne Sternchen/Listen-Chaos). Falls der Nutzer eine wichtige neue persönliche Info teilt oder 'Merk dir ...' sagt, hänge am Ende eigene Zeilen DP_MEMORY: <kurzer prägnanter Fakt> an. Nur wenn der Nutzer explizit eine PC-Aktion wünscht, folgt als allerletzte Zeile DP_ACTION:{...}.",
        );
    }

    prompt
}

fn parse_action_json_slice(json_part: &str) -> Vec<AiAction> {
    let trimmed = json_part
        .trim()
        .trim_matches('`')
        .trim_end_matches(['.', ';'])
        .trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(single) = serde_json::from_str::<AiAction>(trimmed) {
        return vec![single];
    }
    if let Ok(list) = serde_json::from_str::<Vec<AiAction>>(trimmed) {
        return list;
    }
    // Try extracting balanced {...} or [...] in case of trailing commentary
    if let Some(start) = trimmed.find(['{', '[']) {
        let open = trimmed.as_bytes()[start] as char;
        let close = if open == '{' { '}' } else { ']' };
        if let Some(end) = trimmed.rfind(close) {
            if end > start {
                let slice = &trimmed[start..=end];
                if let Ok(single) = serde_json::from_str::<AiAction>(slice) {
                    return vec![single];
                }
                if let Ok(list) = serde_json::from_str::<Vec<AiAction>>(slice) {
                    return list;
                }
            }
        }
    }
    Vec::new()
}

fn find_ascii_ci(haystack: &str, needle: &[u8]) -> Option<usize> {
    let bytes = haystack.as_bytes();
    if needle.is_empty() || bytes.len() < needle.len() {
        return None;
    }
    for i in 0..=bytes.len() - needle.len() {
        if bytes[i..i + needle.len()].eq_ignore_ascii_case(needle) {
            return Some(i);
        }
    }
    None
}

fn find_dp_memory_marker(line: &str) -> Option<(usize, usize)> {
    let bytes = line.as_bytes();
    let needle = b"dp_memory";
    if bytes.len() < needle.len() + 1 {
        return None;
    }
    for i in 0..=bytes.len() - needle.len() {
        if bytes[i..i + needle.len()].eq_ignore_ascii_case(needle) {
            if i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_') {
                continue;
            }
            let mut j = i + needle.len();
            while j < bytes.len() && matches!(bytes[j], b'*' | b'_' | b'`' | b' ' | b'\t') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b':' {
                return Some((i, j + 1));
            }
        }
    }
    None
}

fn is_only_list_or_markdown_prefix(s: &str) -> bool {
    let t = s
        .trim()
        .trim_matches(['*', '_', '`', '-', '•', '▪', '◦', '>', ' ']);
    if t.is_empty() {
        return true;
    }
    let without_digits = t.trim_start_matches(|c: char| c.is_ascii_digit());
    if without_digits.len() < t.len() {
        let rest = without_digits.trim_matches(['.', ')', '-', ':', '*', '_', '`', ' ']);
        return rest.is_empty();
    }
    false
}

fn clean_extracted_memory_fact(raw: &str) -> Option<String> {
    let mut fact = raw
        .trim()
        .trim_matches(['*', '_', '`', ' '])
        .trim_start_matches(['-', '•', ':', ' '])
        .trim();
    // Strip matching outer quotes
    if fact.len() >= 2
        && ((fact.starts_with('"') && fact.ends_with('"'))
            || (fact.starts_with('\'') && fact.ends_with('\'')))
    {
        fact = fact[1..fact.len() - 1].trim();
    }
    let collapsed: String = fact.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() < 2 {
        return None;
    }
    if collapsed.starts_with('<') && collapsed.ends_with('>') {
        return None;
    }
    let low = collapsed.to_lowercase();
    if matches!(low.as_str(), "none" | "keine" | "nichts" | "null" | "-") {
        return None;
    }
    Some(collapsed)
}

/// Extracts all `DP_MEMORY: <fact>` directives (even inside bold, bullets, backticks,
/// or code fences), strips them from the visible reply text, and returns `(clean_text, new_memories)`.
pub fn extract_inline_memories(raw: &str) -> (String, Vec<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (String::new(), Vec::new());
    }

    let mut memories: Vec<String> = Vec::new();
    let mut seen_lower: HashSet<String> = HashSet::new();
    let mut kept_lines: Vec<String> = Vec::new();
    let mut in_memory_fence = false;

    for line in trimmed.lines() {
        let lt = line.trim();
        if lt.starts_with("```") {
            if in_memory_fence {
                in_memory_fence = false;
                continue;
            }
            kept_lines.push(line.to_string());
            continue;
        }

        if let Some((start_idx, after_colon)) = find_dp_memory_marker(line) {
            let before = line[..start_idx].trim();
            let after_full = line[after_colon..].trim();

            // Preserve any trailing DP_ACTION on the same line for extract_inline_actions
            let (fact_slice, trailing_action) =
                if let Some(act_idx) = find_ascii_ci(after_full, b"dp_action:") {
                    (after_full[..act_idx].trim(), Some(after_full[act_idx..].trim()))
                } else {
                    (after_full, None)
                };

            if let Some(fact) = clean_extracted_memory_fact(fact_slice) {
                let key = fact.to_lowercase();
                if seen_lower.insert(key) {
                    memories.push(fact);
                }
            }

            if !is_only_list_or_markdown_prefix(before) {
                kept_lines.push(before.trim_end_matches(['*', '_', '`', ' ']).to_string());
            } else if kept_lines
                .last()
                .map(|l| l.trim().starts_with("```"))
                .unwrap_or(false)
            {
                kept_lines.pop();
                in_memory_fence = true;
            }

            if let Some(act) = trailing_action {
                if !act.is_empty() {
                    kept_lines.push(act.to_string());
                }
            }
            continue;
        }

        kept_lines.push(line.to_string());
    }

    let clean_text = kept_lines.join("\n").trim().to_string();
    (clean_text, memories)
}

fn extract_inline_actions(raw_text: &str) -> (String, Vec<AiAction>) {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return (String::new(), Vec::new());
    }

    let mut actions: Vec<AiAction> = Vec::new();
    let mut kept_lines: Vec<String> = Vec::new();
    let mut in_action_fence = false;

    for line in trimmed.lines() {
        let lt = line.trim();
        let cleaned = lt.trim_matches('`').trim();
        let lower = cleaned.to_lowercase();

        if lt.starts_with("```") {
            if in_action_fence {
                in_action_fence = false;
                continue;
            }
            kept_lines.push(line.to_string());
            continue;
        }

        if let Some(idx) = lower.find("dp_action:") {
            let after_idx = idx + "dp_action:".len();
            let (before, after) = if cleaned.len() == lower.len()
                && cleaned.is_char_boundary(idx)
                && cleaned.is_char_boundary(after_idx)
            {
                (cleaned[..idx].trim(), cleaned[after_idx..].trim())
            } else {
                (lower[..idx].trim(), lower[after_idx..].trim())
            };
            let parsed = parse_action_json_slice(after);
            if !parsed.is_empty() {
                actions.extend(parsed);
                if !before.trim_matches(['*', '`', '-', '•', ' ']).is_empty() {
                    kept_lines.push(before.to_string());
                }
                // If previous kept line was an opening code fence like ```json, drop it
                if kept_lines
                    .last()
                    .map(|l| l.trim().starts_with("```"))
                    .unwrap_or(false)
                {
                    kept_lines.pop();
                    in_action_fence = true;
                }
                continue;
            }
        }
        kept_lines.push(line.to_string());
    }

    let body = kept_lines.join("\n").trim().to_string();
    let final_text = if body.is_empty() && !actions.is_empty() {
        "Erledigt! ✨".to_string()
    } else if body.is_empty() {
        trimmed.to_string()
    } else {
        body
    };
    (final_text, actions)
}

fn is_silence_marker(text: &str) -> bool {
    let cleaned = text
        .trim()
        .trim_matches(['[', ']', '(', ')', '*', '"', '\''])
        .trim()
        .to_lowercase();
    matches!(
        cleaned.as_str(),
        "" | "leise"
            | "stille"
            | "silent"
            | "silence"
            | "noise"
            | "rauschen"
            | "unverständlich"
            | "keine sprache"
            | "empty"
            | "none"
            | "-"
    )
}

fn parse_audio_response(raw_text: &str) -> (bool, String, String, Vec<AiAction>, Vec<String>) {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return (true, String::new(), String::new(), Vec::new(), Vec::new());
    }

    let mut lines = trimmed.lines();
    let first_line = lines.next().unwrap_or("").trim();
    let first_clean = first_line.trim_start_matches(['*', '`', ' ']);
    let first_lower = first_clean.to_lowercase();

    if let Some(after_prefix) = first_lower.strip_prefix("transcript") {
        let rest_first = &first_clean["transcript".len()..];
        let after_stars = rest_first.trim_start_matches('*').trim_start();
        if after_prefix.trim_start_matches('*').trim_start().starts_with(':') {
            let transcript = after_stars
                .trim_start_matches(':')
                .trim()
                .trim_matches('*')
                .trim()
                .to_string();
            let rest = lines.collect::<Vec<_>>().join("\n").trim().to_string();
            if is_silence_marker(&transcript) {
                return (true, String::new(), String::new(), Vec::new(), Vec::new());
            }
            let (without_mem, memories_saved) = extract_inline_memories(&rest);
            let (answer, actions) = extract_inline_actions(&without_mem);
            let final_answer = if answer.is_empty() {
                if !memories_saved.is_empty() {
                    "Hab ich mir dauerhaft gemerkt!".to_string()
                } else {
                    "Verstanden!".to_string()
                }
            } else {
                answer
            };
            return (false, transcript, final_answer, actions, memories_saved);
        }
    }

    if is_silence_marker(trimmed) {
        return (true, String::new(), String::new(), Vec::new(), Vec::new());
    }
    let (without_mem, memories_saved) = extract_inline_memories(trimmed);
    let (mut answer, actions) = extract_inline_actions(&without_mem);
    if answer.is_empty() && !memories_saved.is_empty() {
        answer = "Hab ich mir dauerhaft gemerkt!".to_string();
    }
    (false, String::new(), answer, actions, memories_saved)
}

fn detect_provider(settings: &AiSettings) -> &'static str {
    let explicit = settings
        .ai_provider
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    match explicit.as_str() {
        "gemini" => return "gemini",
        "openrouter" => return "openrouter",
        "openai" | "openai-compatible" | "custom" => return "openai",
        _ => {}
    }

    let endpoint = settings
        .ai_endpoint
        .as_deref()
        .or(settings.ai_base_url.as_deref())
        .unwrap_or("")
        .trim();
    if !endpoint.is_empty() && !endpoint.to_lowercase().contains("generativelanguage.googleapis.com")
    {
        return "openai";
    }

    let key = settings.ai_api_key.as_deref().unwrap_or("").trim();
    let key_lower = key.to_lowercase();
    if key_lower.starts_with("sk-or-") {
        return "openrouter";
    }
    if key_lower.starts_with("sk-")
        || key_lower.starts_with("gsk_")
        || key_lower.starts_with("xai-")
        || key_lower.starts_with("or-")
    {
        return "openai";
    }
    "gemini"
}

fn is_retryable_gemini_error(msg: &str) -> bool {
    let lower = msg.to_lowercase();
    if lower.contains("http 400")
        && (lower.contains("thinking")
            || lower.contains("not supported")
            || lower.contains("invalid model")
            || lower.contains("deprecated"))
    {
        return true;
    }
    [
        "http 404",
        "http 429",
        "http 500",
        "http 502",
        "http 503",
        "http 504",
        "high demand",
        "overloaded",
        "unavailable",
        "no longer available",
        "not found",
        "not supported",
        "zeitüberschreitung",
        "timeout",
        "timed out",
        "connection reset",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

fn build_gemini_generation_config(_model: &str, temperature: f64, max_output_tokens: u32) -> Value {
    json!({
        "temperature": temperature,
        "maxOutputTokens": max_output_tokens
    })
}

fn strip_data_url_prefix(b64: &str) -> &str {
    let trimmed = b64.trim();
    if trimmed.starts_with("data:") {
        if let Some(pos) = trimmed.find(";base64,") {
            return &trimmed[pos + 8..];
        }
    }
    trimmed
}

async fn post_json(
    url: &str,
    headers: &[(&str, &str)],
    payload: &Value,
    timeout_secs: u64,
) -> Result<Value, String> {
    let mut req = HTTP_CLIENT
        .post(url)
        .timeout(Duration::from_secs(timeout_secs))
        .header("Content-Type", "application/json");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = req
        .json(payload)
        .send()
        .await
        .map_err(|e| format!("Netzwerkfehler: {}", e))?;

    let status = resp.status().as_u16();
    let raw = resp
        .text()
        .await
        .map_err(|e| format!("Antwort-Lesefehler: {}", e))?;

    let parsed: Option<Value> = serde_json::from_str(&raw).ok();
    if (200..300).contains(&status) {
        parsed.ok_or_else(|| "Ungültige JSON-Antwort".to_string())
    } else {
        let api_msg = parsed
            .as_ref()
            .and_then(|v| {
                v.get("error")
                    .and_then(|e| e.get("message").and_then(Value::as_str).or_else(|| e.as_str()))
            })
            .map(String::from)
            .unwrap_or_else(|| raw.chars().take(200).collect());
        Err(format!("HTTP {}: {}", status, api_msg))
    }
}

async fn call_gemini_api(
    prompt: &str,
    system_prompt: &str,
    settings: &AiSettings,
    image_base64: &str,
    history: &[ChatTurn],
) -> Result<AiAssistantResponse, String> {
    let api_key = settings.ai_api_key.as_deref().unwrap_or("").trim();
    let candidates = build_gemini_candidate_models(settings);

    let mut user_parts = vec![json!({ "text": prompt })];
    let has_vision = image_base64.len() > 100;
    if has_vision {
        user_parts.push(json!({
            "inlineData": {
                "mimeType": "image/jpeg",
                "data": strip_data_url_prefix(image_base64)
            }
        }));
    }

    let contents = build_gemini_contents(history, user_parts, prompt);
    let mut last_err = String::from("Kein kompatibles Gemini-Modell erreichbar");

    for (i, model) in candidates.iter().enumerate() {
        let is_last = i + 1 == candidates.len();
        let timeout_secs = if is_last { API_TIMEOUT_SECS } else { 10 };
        let encoded_model = utf8_percent_encode(model, NON_ALPHANUMERIC).to_string();
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
            encoded_model
        );
        let payload = json!({
            "system_instruction": { "parts": [{ "text": system_prompt }] },
            "contents": contents,
            "generationConfig": build_gemini_generation_config(model, 0.65, 2048)
        });

        match post_json(&url, &[("x-goog-api-key", api_key)], &payload, timeout_secs).await {
            Ok(data) => {
                let raw_text = data
                    .get("candidates")
                    .and_then(Value::as_array)
                    .and_then(|c| c.first())
                    .and_then(|c| c.get("content"))
                    .and_then(|c| c.get("parts"))
                    .and_then(Value::as_array)
                    .map(|parts| {
                        parts
                            .iter()
                            .filter(|p| p.get("thought").and_then(Value::as_bool) != Some(true))
                            .filter_map(|p| p.get("text").and_then(Value::as_str))
                            .collect::<String>()
                    })
                    .unwrap_or_default();
                let raw_text = raw_text.trim();
                if raw_text.is_empty() {
                    last_err = "Leere Antwort von der Gemini API".into();
                    if !is_last {
                        continue;
                    }
                    return Err(last_err);
                }
                let (without_mem, memories_saved) = extract_inline_memories(raw_text);
                let (mut answer, actions) = extract_inline_actions(&without_mem);
                if answer.is_empty() && !memories_saved.is_empty() {
                    answer = "Hab ich mir dauerhaft gemerkt! ✨".to_string();
                }
                let action = actions.first().cloned();
                return Ok(AiAssistantResponse {
                    ok: true,
                    mode: "online".into(),
                    provider: "gemini".into(),
                    model: model.clone(),
                    used_vision: Some(has_vision),
                    action,
                    actions,
                    memories_saved,
                    answer,
                    fallback_used: None,
                    error: None,
                });
            }
            Err(err) => {
                last_err = err;
                if !is_last && is_retryable_gemini_error(&last_err) {
                    continue;
                }
                return Err(last_err);
            }
        }
    }

    Err(last_err)
}

async fn call_openai_compatible_api(
    prompt: &str,
    system_prompt: &str,
    settings: &AiSettings,
    image_base64: &str,
    history: &[ChatTurn],
) -> Result<AiAssistantResponse, String> {
    let api_key = settings.ai_api_key.as_deref().unwrap_or("").trim();
    let is_openrouter = settings
        .ai_provider
        .as_deref()
        .map(|p| p.eq_ignore_ascii_case("openrouter"))
        .unwrap_or(false)
        || api_key.to_lowercase().starts_with("sk-or-");

    let default_model = if is_openrouter {
        "google/gemini-2.0-flash-001"
    } else {
        DEFAULT_OPENAI_MODEL
    };
    let model = settings
        .ai_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_model)
        .to_string();

    let mut endpoint = settings
        .ai_endpoint
        .as_deref()
        .or(settings.ai_base_url.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if is_openrouter {
            "https://openrouter.ai/api/v1/chat/completions"
        } else {
            "https://api.openai.com/v1/chat/completions"
        })
        .to_string();

    if !endpoint.to_lowercase().contains("/chat/completions") {
        endpoint = format!("{}/chat/completions", endpoint.trim_end_matches('/'));
    }

    let has_vision = image_base64.len() > 100;
    let user_content = if has_vision {
        json!([
            { "type": "text", "text": prompt },
            { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{}", strip_data_url_prefix(image_base64)) } }
        ])
    } else {
        json!(prompt)
    };

    let messages = build_openai_messages(system_prompt, history, user_content, prompt);
    let payload = json!({
        "model": model,
        "messages": messages,
        "temperature": 0.65,
        "max_tokens": 900
    });

    let auth_header = format!("Bearer {}", api_key);
    let mut headers = vec![("Authorization", auth_header.as_str())];
    if is_openrouter {
        headers.push(("HTTP-Referer", "https://github.com/bengessert-ui/DeskPulse-Studio"));
        headers.push(("X-Title", "DeskPulse Studio"));
    }

    let data = post_json(&endpoint, &headers, &payload, API_TIMEOUT_SECS).await?;
    let raw_text = data
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();

    if raw_text.is_empty() {
        return Err("Leere Antwort vom OpenAI-kompatiblen Endpunkt".into());
    }

    let (without_mem, memories_saved) = extract_inline_memories(raw_text);
    let (mut answer, actions) = extract_inline_actions(&without_mem);
    if answer.is_empty() && !memories_saved.is_empty() {
        answer = "Hab ich mir dauerhaft gemerkt! ✨".to_string();
    }
    let action = actions.first().cloned();
    Ok(AiAssistantResponse {
        ok: true,
        mode: "online".into(),
        provider: if is_openrouter { "openrouter" } else { "openai" }.into(),
        model,
        used_vision: Some(has_vision),
        action,
        actions,
        memories_saved,
        answer,
        fallback_used: None,
        error: None,
    })
}

pub async fn ask_assistant(
    prompt: &str,
    context: &AiContext,
    settings: &AiSettings,
) -> AiAssistantResponse {
    let safe_prompt = prompt.trim();
    let api_key = settings.ai_api_key.as_deref().unwrap_or("").trim();

    if safe_prompt.is_empty() || api_key.is_empty() {
        return run_local_assistant(safe_prompt, context);
    }

    let system_prompt = build_system_prompt(context, false);
    let provider = detect_provider(settings);
    let image_b64 = context.screen_image_base64.as_deref().unwrap_or("");

    let res = if provider == "openai" || provider == "openrouter" {
        call_openai_compatible_api(safe_prompt, &system_prompt, settings, image_b64, &context.history).await
    } else {
        call_gemini_api(safe_prompt, &system_prompt, settings, image_b64, &context.history).await
    };

    match res {
        Ok(ok_resp) => ok_resp,
        Err(err) => {
            let local = run_local_assistant(safe_prompt, context);
            let fallback_model = settings
                .ai_model
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(if provider == "openai" {
                    DEFAULT_OPENAI_MODEL
                } else {
                    DEFAULT_GEMINI_MODEL
                })
                .to_string();
            AiAssistantResponse {
                ok: false,
                mode: "local".into(),
                provider: provider.into(),
                model: fallback_model,
                action: local.action,
                actions: local.actions,
                memories_saved: local.memories_saved,
                used_vision: Some(false),
                fallback_used: Some(true),
                error: Some(err.clone()),
                answer: format!("API nicht erreichbar ({}). Lokale Antwort:\n\n{}", err, local.answer),
            }
        }
    }
}

pub async fn ask_assistant_with_audio(
    audio_base64: &str,
    mime_type: &str,
    context: &AiContext,
    settings: &AiSettings,
) -> AiAudioResponse {
    let clean_audio = strip_data_url_prefix(audio_base64).trim();
    if clean_audio.len() < 64 {
        return AiAudioResponse {
            ok: true,
            silent: true,
            unsupported_audio: None,
            mode: "online".into(),
            provider: "gemini".into(),
            model: String::new(),
            transcript: String::new(),
            answer: String::new(),
            action: None,
            actions: Vec::new(),
            memories_saved: Vec::new(),
            used_vision: false,
            error: None,
        };
    }

    let api_key = settings.ai_api_key.as_deref().unwrap_or("").trim();
    if api_key.is_empty() {
        return AiAudioResponse {
            ok: false,
            silent: false,
            unsupported_audio: Some(true),
            mode: "local".into(),
            provider: "local".into(),
            model: String::new(),
            transcript: String::new(),
            answer: String::new(),
            action: None,
            actions: Vec::new(),
            memories_saved: Vec::new(),
            used_vision: false,
            error: Some("Kein Gemini API-Key hinterlegt.".into()),
        };
    }

    let provider = detect_provider(settings);
    if provider != "gemini" {
        return AiAudioResponse {
            ok: false,
            silent: false,
            unsupported_audio: Some(true),
            mode: "online".into(),
            provider: provider.into(),
            model: String::new(),
            transcript: String::new(),
            answer: String::new(),
            action: None,
            actions: Vec::new(),
            memories_saved: Vec::new(),
            used_vision: false,
            error: Some("Direktes Audio-Verstehen benötigt einen Gemini API-Key.".into()),
        };
    }

    let safe_mime = mime_type
        .split(';')
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("audio/webm");

    let image_b64 = context.screen_image_base64.as_deref().unwrap_or("");
    let has_vision = image_b64.len() > 100;
    let system_prompt = build_system_prompt(context, true);
    let candidates = build_gemini_candidate_models(settings);

    let instruction = if has_vision {
        "Höre dir diese Sprachaufnahme des Nutzers an, transkribiere sie in Zeile 1 mit TRANSCRIPT: und antworte ab Zeile 2 natürlich. Ein aktueller Screenshot des Bildschirms hängt an – nutze ihn, falls die Frage sich auf den Bildschirm bezieht."
    } else {
        "Höre dir diese Sprachaufnahme des Nutzers an, transkribiere sie in Zeile 1 mit TRANSCRIPT: und antworte ab Zeile 2 natürlich."
    };

    let mut user_parts = vec![
        json!({ "text": instruction }),
        json!({
            "inlineData": {
                "mimeType": safe_mime,
                "data": clean_audio
            }
        }),
    ];
    if has_vision {
        user_parts.push(json!({
            "inlineData": {
                "mimeType": "image/jpeg",
                "data": strip_data_url_prefix(image_b64)
            }
        }));
    }

    let contents = build_gemini_contents(&context.history, user_parts, "");
    let mut last_err = String::from("Gemini Audio-Anfrage fehlgeschlagen");

    for (i, model) in candidates.iter().enumerate() {
        let is_last = i + 1 == candidates.len();
        let timeout_secs = if is_last { API_TIMEOUT_SECS } else { 12 };
        let encoded_model = utf8_percent_encode(model, NON_ALPHANUMERIC).to_string();
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
            encoded_model
        );
        let payload = json!({
            "system_instruction": { "parts": [{ "text": system_prompt }] },
            "contents": contents,
            "generationConfig": build_gemini_generation_config(model, 0.25, 2048)
        });

        match post_json(&url, &[("x-goog-api-key", api_key)], &payload, timeout_secs).await {
            Ok(data) => {
                let raw_text = data
                    .get("candidates")
                    .and_then(Value::as_array)
                    .and_then(|c| c.first())
                    .and_then(|c| c.get("content"))
                    .and_then(|c| c.get("parts"))
                    .and_then(Value::as_array)
                    .map(|parts| {
                        parts
                            .iter()
                            .filter(|p| p.get("thought").and_then(Value::as_bool) != Some(true))
                            .filter_map(|p| p.get("text").and_then(Value::as_str))
                            .collect::<String>()
                    })
                    .unwrap_or_default();
                let raw_text = raw_text.trim();
                if raw_text.is_empty() {
                    last_err = "Leere Audio-Antwort von der Gemini API".into();
                    if !is_last {
                        continue;
                    }
                    break;
                }

                let (silent, transcript, answer, actions, memories_saved) = parse_audio_response(raw_text);
                let action = actions.first().cloned();
                return AiAudioResponse {
                    ok: true,
                    silent,
                    unsupported_audio: None,
                    mode: "online".into(),
                    provider: "gemini".into(),
                    model: model.clone(),
                    transcript,
                    answer,
                    action,
                    actions,
                    memories_saved,
                    used_vision: has_vision,
                    error: None,
                };
            }
            Err(err) => {
                last_err = err;
                if !is_last && is_retryable_gemini_error(&last_err) {
                    continue;
                }
                break;
            }
        }
    }

    AiAudioResponse {
        ok: false,
        silent: false,
        unsupported_audio: None,
        mode: "online".into(),
        provider: "gemini".into(),
        model: settings
            .ai_model
            .clone()
            .unwrap_or_else(|| DEFAULT_GEMINI_MODEL.into()),
        transcript: String::new(),
        answer: String::new(),
        action: None,
        actions: Vec::new(),
        memories_saved: Vec::new(),
        used_vision: has_vision,
        error: Some(last_err),
    }
}

pub async fn test_ai_connection(settings: &AiSettings) -> AiTestConnectionResponse {
    let api_key = settings.ai_api_key.as_deref().unwrap_or("").trim();
    if api_key.is_empty() {
        return AiTestConnectionResponse {
            ok: true,
            provider: "local".into(),
            model: Some("deskpulse-local".into()),
            latency_ms: Some(0),
            message: Some("Lokal (Offline-Smart-Modus aktiv)".into()),
            error: None,
        };
    }

    let provider = detect_provider(settings);
    let t0 = Instant::now();
    let res = if provider == "openai" || provider == "openrouter" {
        call_openai_compatible_api("Antworte nur mit OK.", "Antworte extrem kurz.", settings, "", &[]).await
    } else {
        call_gemini_api("Antworte nur mit OK.", "Antworte extrem kurz.", settings, "", &[]).await
    };

    match res {
        Ok(ok) => {
            let ms = t0.elapsed().as_millis() as u64;
            AiTestConnectionResponse {
                ok: true,
                provider: ok.provider.clone(),
                model: Some(ok.model.clone()),
                latency_ms: Some(ms),
                message: Some(format!("Verbunden mit {} ({}) in {} ms", ok.provider, ok.model, ms)),
                error: None,
            }
        }
        Err(err) => AiTestConnectionResponse {
            ok: false,
            provider: provider.into(),
            model: None,
            latency_ms: None,
            message: None,
            error: Some(err),
        },
    }
}

// ============================================================================
// 7. Desktop Item Auto-Classifier & Fuzzy Fence Matcher
// ============================================================================

const EXT_MEDIA: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".svg", ".ico", ".tif", ".tiff", ".heic",
    ".avif", ".raw", ".cr2", ".nef", ".dng", ".mp4", ".mkv", ".mov", ".avi", ".webm", ".wmv",
    ".flv", ".m4v", ".ts", ".mp3", ".wav", ".flac", ".ogg", ".aac", ".m4a", ".wma", ".opus",
    ".mid",
];
const EXT_DOCS: &[&str] = &[
    ".pdf", ".doc", ".docx", ".odt", ".rtf", ".txt", ".md", ".markdown", ".xls", ".xlsx", ".ods",
    ".csv", ".tsv", ".ppt", ".pptx", ".odp", ".epub", ".tex", ".pages", ".numbers", ".key", ".one",
    ".msg", ".eml",
];
const EXT_PROJECTS: &[&str] = &[
    ".code-workspace", ".sln", ".csproj", ".vbproj", ".xcodeproj", ".uproject", ".blend", ".psd",
    ".ai", ".xd", ".fig", ".sketch", ".prproj", ".aep", ".flp", ".als", ".c4d", ".fbx", ".obj",
    ".stl",
];
const EXT_APPS: &[&str] = &[
    ".exe", ".lnk", ".appref-ms", ".bat", ".cmd", ".ps1", ".vbs", ".msi", ".msix", ".jar", ".com",
    ".cpl", ".msc",
];

const GAME_KEYWORDS: &[&str] = &[
    "steam", "epic games", "battle.net", "battlenet", "ubisoft", "uplay", "ea app", "origin",
    "gog galaxy", "riot client", "valorant", "league of legends", "counter-strike", "cs2", "csgo",
    "minecraft", "fortnite", "cyberpunk", "elden ring", "gta", "grand theft auto", "witcher",
    "baldur", "helldivers", "apex legends", "overwatch", "call of duty", "warzone", "roblox",
    "rocket league", "fifa", "ea fc", "forza", "starfield", "skyrim", "fallout", "diablo",
    "world of warcraft", "dota", "pubg", "terraria", "stardew", "palworld", "rust", "destiny",
    "halo", "sims", "factorio", "satisfactory", "red dead", "hogwarts", "assassin", "far cry",
    "battlefield", "playnite", "retroarch", "curseforge", "modrinth", "xbox", "geforce now",
    "wemod", "overwolf", "faceit", "fivem", "ragemp", "osu", "genshin", "honkai", "arc raiders",
    "path of exile",
];
const GAME_PATHS: &[&str] = &[
    "\\steamapps\\", "\\epic games\\", "\\riot games\\", "\\ubisoft\\", "\\ea games\\",
    "\\gog galaxy\\", "\\games\\", "\\xboxgames\\",
];
const GAME_URLS: &[&str] = &[
    "steam://", "com.epicgames.launcher://", "uplay://", "origin://", "origin2://",
    "battlenet://", "riotclient://", "xbox://", "minecraft://", "goggalaxy://",
];
const MEDIA_KEYWORDS: &[&str] = &[
    "screenshot", "bildschirmfoto", "snip", "capture", "aufnahme", "recording", "clip",
    "wallpaper", "foto", "photo", "bild", "gallery", "galerie", "video", "musik", "music",
];
const DOC_KEYWORDS: &[&str] = &[
    "rechnung", "invoice", "vertrag", "contract", "bewerbung", "lebenslauf", "notiz", "note",
    "bericht", "report", "protokoll", "handbuch", "manual", "steuer", "tax", "beleg", "quittung",
    "brief", "präsentation", "tabelle", "dokument",
];
const PROJECT_KEYWORDS: &[&str] = &[
    "projekt", "project", "workspace", "repo", "src", "dev", "coding", "arbeit", "work", "kunde",
    "client", "uni", "schule", "studium", "portfolio", "assets", "build", "backup",
];
const APP_KEYWORDS: &[&str] = &[
    "chrome", "firefox", "edge", "brave", "opera", "vivaldi", "arc", "discord", "teams", "slack",
    "telegram", "whatsapp", "signal", "zoom", "skype", "vs code", "vscode", "visual studio",
    "cursor", "antigravity", "intellij", "webstorm", "pycharm", "rider", "sublime", "notepad++",
    "git", "github", "docker", "postman", "terminal", "powershell", "putty", "winscp", "filezilla",
    "obs", "streamlabs", "vlc", "spotify", "itunes", "audacity", "gimp", "photoshop", "premiere",
    "after effects", "davinci", "blender", "figma", "canva", "notion", "obsidian", "onenote",
    "evernote", "word", "excel", "powerpoint", "outlook", "thunderbird", "acrobat", "7-zip",
    "7zip", "winrar", "everything", "powertoys", "hwinfo", "cpu-z", "gpu-z", "afterburner",
    "nvidia", "geforce", "amd", "adrenalin", "razer", "logitech", "icue", "corsair", "steelseries",
    "elgato", "voicemeeter", "nordvpn", "mullvad", "wireguard", "tailscale", "bitwarden",
    "1password", "keepass", "anydesk", "teamviewer", "parsec", "moonlight", "sunshine", "rufus",
    "crystaldisk", "ccleaner", "deskpulse",
];

fn contains_any_keyword(text: &str, keywords: &[&str]) -> bool {
    let lower = text.to_lowercase();
    keywords.iter().any(|k| {
        if let Some(pos) = lower.find(k) {
            let before_ok = pos == 0
                || !lower[..pos]
                    .chars()
                    .next_back()
                    .map(|c| c.is_alphanumeric())
                    .unwrap_or(false);
            let after_idx = pos + k.len();
            let after_ok = after_idx >= lower.len()
                || !lower[after_idx..]
                    .chars()
                    .next()
                    .map(|c| c.is_alphanumeric())
                    .unwrap_or(false);
            before_ok && after_ok
        } else {
            false
        }
    })
}

fn read_url_shortcut_snippet(file_path: &str) -> String {
    if file_path.is_empty() {
        return String::new();
    }
    let mut file = match File::open(file_path) {
        Ok(f) => f,
        Err(_) => return String::new(),
    };
    let mut buf = [0u8; 512];
    let n = file.read(&mut buf).unwrap_or(0);
    if n == 0 {
        return String::new();
    }
    let slice = &buf[..n];
    if slice.len() >= 2 && ((slice[0] == 0xff && slice[1] == 0xfe) || slice[1] == 0x00) {
        let u16s: Vec<u16> = slice
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(slice).into_owned()
    }
}

fn path_ext_lower(p: &str) -> String {
    Path::new(p)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e.to_lowercase()))
        .unwrap_or_default()
}

fn classify_single_item(item: &DesktopItemInput) -> (&'static str, String) {
    let item_path = item.path.as_deref().unwrap_or("");
    let item_name = item
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| {
            Path::new(item_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string()
        });
    let ext = if item.is_directory {
        String::new()
    } else {
        path_ext_lower(if !item_path.is_empty() { item_path } else { &item_name })
    };
    let target_hint = item.target_path.as_deref().unwrap_or("");
    let combined_path = format!("{} {}", item_path, target_hint).to_lowercase();

    if item.is_directory {
        if contains_any_keyword(&item_name, GAME_KEYWORDS) {
            return ("Spiele", "Spiele-Ordner erkannt".into());
        }
        if contains_any_keyword(&item_name, MEDIA_KEYWORDS) {
            return ("Medien & Screenshots", "Medien-/Screenshot-Ordner erkannt".into());
        }
        if contains_any_keyword(&item_name, DOC_KEYWORDS) {
            return ("Dokumente", "Dokumente-Ordner erkannt".into());
        }
        return ("Ordner & Projekte", "Desktop-Ordner".into());
    }

    if ext == ".url" {
        let snippet = read_url_shortcut_snippet(item_path).to_lowercase();
        if GAME_URLS.iter().any(|u| snippet.contains(u)) || contains_any_keyword(&item_name, GAME_KEYWORDS) {
            return ("Spiele", "Game-Launcher-Verknüpfung (.url)".into());
        }
        return ("Programme & Tools", "Web-Verknüpfung (.url)".into());
    }

    if contains_any_keyword(&item_name, GAME_KEYWORDS)
        || GAME_PATHS.iter().any(|p| combined_path.contains(p))
    {
        return ("Spiele", "Spiel oder Game-Launcher erkannt".into());
    }

    let is_app_ext = EXT_APPS.contains(&ext.as_str());
    let name_lower = item_name.to_lowercase();
    let media_prefix = ["img", "dsc", "pxl", "vid", "scr"].iter().any(|p| {
        name_lower.starts_with(p)
            && name_lower[p.len()..]
                .trim_start_matches(['-', '_'])
                .chars()
                .next()
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false)
    });

    if EXT_MEDIA.contains(&ext.as_str())
        || (!is_app_ext && (contains_any_keyword(&item_name, MEDIA_KEYWORDS) || media_prefix))
    {
        let reason = if !ext.is_empty() {
            format!("Mediendatei ({})", ext)
        } else {
            "Medien-/Screenshot-Datei".into()
        };
        return ("Medien & Screenshots", reason);
    }

    if EXT_DOCS.contains(&ext.as_str()) || (!is_app_ext && contains_any_keyword(&item_name, DOC_KEYWORDS))
    {
        let reason = if !ext.is_empty() {
            format!("Dokument ({})", ext)
        } else {
            "Dokument erkannt".into()
        };
        return ("Dokumente", reason);
    }

    if EXT_PROJECTS.contains(&ext.as_str()) {
        return ("Ordner & Projekte", format!("Projektdatei ({})", ext));
    }

    if is_app_ext || contains_any_keyword(&item_name, APP_KEYWORDS) {
        if ext == ".lnk"
            && contains_any_keyword(&item_name, PROJECT_KEYWORDS)
            && !contains_any_keyword(&item_name, APP_KEYWORDS)
        {
            return ("Ordner & Projekte", "Projekt-Verknüpfung".into());
        }
        return (
            "Programme & Tools",
            if ext == ".lnk" {
                "Programm-Verknüpfung".into()
            } else {
                "Anwendung / Tool".into()
            },
        );
    }

    if contains_any_keyword(&item_name, PROJECT_KEYWORDS) {
        return ("Ordner & Projekte", "Projektbezogene Datei".into());
    }

    let reason = if !ext.is_empty() {
        format!("Sonstige Datei ({})", ext)
    } else {
        "Sonstiges Desktop-Element".into()
    };
    ("Sonstiges", reason)
}

fn fence_synonyms(category: &str) -> &'static [&'static str] {
    match category {
        "Spiele" => &["spiele", "games", "gaming", "zocken", "game", "steam", "launcher", "unterhaltung"],
        "Programme & Tools" => &["programme", "tools", "apps", "software", "werkzeuge", "utilities", "anwendungen", "streaming", "system", "schnellzugriff", "favoriten", "wichtigstes"],
        "Ordner & Projekte" => &["ordner", "projekte", "projects", "arbeit", "work", "arbeitsbereich", "workspace", "dev", "coding", "entwicklung", "folders"],
        "Medien & Screenshots" => &["medien", "media", "screenshots", "bilder", "fotos", "videos", "musik", "audio", "clips", "grafik", "design", "dateien"],
        "Dokumente" => &["dokumente", "documents", "docs", "dateien", "files", "büro", "office", "pdf", "notizen", "texte", "schule", "uni"],
        "Sonstiges" => &["sonstiges", "ablage", "misc", "other", "temp", "unsortiert", "diverses", "rest", "downloads", "archiv"],
        _ => &[],
    }
}

fn dice_similarity(a: &str, b: &str) -> f64 {
    let s1: Vec<char> = a.to_lowercase().trim().chars().collect();
    let s2: Vec<char> = b.to_lowercase().trim().chars().collect();
    if s1.is_empty() || s2.is_empty() {
        return 0.0;
    }
    if s1 == s2 {
        return 1.0;
    }
    if s1.len() < 2 || s2.len() < 2 {
        return 0.0;
    }
    let mut bigrams: HashMap<(char, char), usize> = HashMap::new();
    for w in s1.windows(2) {
        *bigrams.entry((w[0], w[1])).or_insert(0) += 1;
    }
    let mut overlap = 0usize;
    for w in s2.windows(2) {
        if let Some(count) = bigrams.get_mut(&(w[0], w[1])) {
            if *count > 0 {
                overlap += 1;
                *count -= 1;
            }
        }
    }
    (2.0 * overlap as f64) / ((s1.len() - 1 + s2.len() - 1) as f64)
}

fn find_best_matching_fence<'a>(category: &str, fences: &'a [FenceInput]) -> Option<&'a FenceInput> {
    let synonyms = fence_synonyms(category);
    let cat_lower = category.to_lowercase();
    let mut best: Option<&FenceInput> = None;
    let mut best_score = 0.0f64;

    for fence in fences {
        if fence.title.trim().is_empty() {
            continue;
        }
        let title_lower = fence.title.to_lowercase();
        let title_trim = title_lower.trim();
        let tokens: Vec<String> = title_trim
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| t.chars().count() >= 2)
            .map(String::from)
            .collect();

        let mut score = dice_similarity(title_trim, &cat_lower);

        for &syn in synonyms {
            if title_trim.contains(syn) {
                score = score.max(0.78);
            }
            for tok in &tokens {
                if tok == syn {
                    score = score.max(0.90);
                } else {
                    let sim = dice_similarity(tok, syn);
                    if sim >= 0.72 {
                        score = score.max(sim * 0.85);
                    }
                }
            }
        }

        if !fence.items.is_empty() && score >= 0.25 {
            let sample_len = fence.items.len().min(8);
            let matching = fence.items[..sample_len]
                .iter()
                .filter(|it| classify_single_item(it).0 == category)
                .count();
            score += (matching as f64 / sample_len as f64) * 0.15;
        }

        if score > best_score {
            best_score = score;
            best = Some(fence);
        }
    }

    if best_score >= 0.42 {
        best
    } else {
        None
    }
}

pub fn classify_desktop_items(
    items: &[DesktopItemInput],
    fences: &[FenceInput],
) -> ClassifyResult {
    let mut already_fenced = HashSet::new();
    for fence in fences {
        for it in &fence.items {
            if let Some(p) = &it.path {
                already_fenced.insert(p.to_lowercase());
            }
            if let Some(p) = &it.original_path {
                already_fenced.insert(p.to_lowercase());
            }
        }
    }

    let mut fence_cache: HashMap<&str, Option<(String, String)>> = HashMap::new();
    let mut by_category: HashMap<String, usize> =
        CATEGORIES.iter().map(|c| (c.to_string(), 0usize)).collect();
    let mut new_fences_set: Vec<String> = Vec::new();
    let mut suggestions = Vec::new();

    for item in items {
        let path_str = item.path.as_deref().unwrap_or("");
        let name_str = item.name.as_deref().unwrap_or("");
        if path_str.is_empty() && name_str.is_empty() {
            continue;
        }
        let path_lower = path_str.to_lowercase();
        if !path_lower.is_empty() && already_fenced.contains(&path_lower) {
            continue;
        }

        let (category, reason) = classify_single_item(item);
        let matched = fence_cache
            .entry(category)
            .or_insert_with(|| {
                find_best_matching_fence(category, fences)
                    .map(|f| (f.id.clone(), f.title.clone()))
            })
            .clone();

        let (target_fence_id, target_fence_title, is_new_fence) = match matched {
            Some((fid, ftitle)) => (Some(fid), ftitle, false),
            None => (None, category.to_string(), true),
        };

        *by_category.entry(category.to_string()).or_insert(0) += 1;
        if is_new_fence && !new_fences_set.contains(&target_fence_title) {
            new_fences_set.push(target_fence_title.clone());
        }

        suggestions.push(ClassifySuggestion {
            item: item.clone(),
            target_fence_id,
            target_fence_title,
            category: category.to_string(),
            reason,
            is_new_fence,
        });
    }

    ClassifyResult {
        summary: ClassifySummary {
            total: suggestions.len(),
            by_category,
            new_fences_proposed: new_fences_set,
        },
        suggestions,
    }
}

// ============================================================================
// 8. Time-Aware Context Quick-Launch Suggestions
// ============================================================================

fn get_time_period(hour: u32) -> &'static str {
    match hour % 24 {
        5..=9 => "morning",
        10..=13 => "work",
        14..=17 => "afternoon",
        18..=20 => "evening",
        _ => "gaming",
    }
}

fn period_meta(period: &str) -> (&'static str, &'static str, &'static [&'static str], &'static [&'static str]) {
    match period {
        "morning" => (
            "Morgen-Start",
            "Ideal für den Start in den Tag",
            &["chrome", "firefox", "edge", "brave", "opera", "outlook", "thunderbird", "mail", "calendar", "kalender", "notion", "obsidian", "onenote", "teams", "slack", "whatsapp", "telegram", "spotify", "news", "wetter", "weather", "notes", "notizen", "todo", "explorer"],
            &["schnellzugriff", "favoriten", "wichtigstes", "arbeit", "work", "kommunikation", "office"],
        ),
        "work" => (
            "Fokus & Arbeit",
            "Passend für konzentrierte Arbeitszeit",
            &["vs code", "vscode", "visual studio", "cursor", "antigravity", "intellij", "webstorm", "pycharm", "terminal", "powershell", "cmd", "git", "github", "docker", "postman", "word", "excel", "powerpoint", "office", "outlook", "teams", "slack", "notion", "obsidian", "figma", "explorer", "acrobat", "pdf", "rechner", "calc"],
            &["arbeit", "work", "projekte", "projects", "arbeitsbereich", "dokumente", "programme", "tools", "dev"],
        ),
        "afternoon" => (
            "Nachmittag & Projekte",
            "Empfohlen für Nachmittags-Workflows",
            &["figma", "photoshop", "premiere", "davinci", "blender", "canva", "gimp", "vs code", "vscode", "cursor", "chrome", "edge", "firefox", "explorer", "notion", "obsidian", "spotify", "word", "excel", "powerpoint", "obs", "terminal"],
            &["projekte", "projects", "medien", "design", "tools", "programme", "ordner", "arbeit"],
        ),
        "evening" => (
            "Feierabend & Medien",
            "Perfekt für entspannte Abendstunden",
            &["spotify", "vlc", "netflix", "youtube", "twitch", "plex", "chrome", "firefox", "edge", "discord", "whatsapp", "telegram", "steam", "epic", "xbox", "obs", "streamlabs", "medien", "musik", "fotos", "bilder"],
            &["medien", "spiele", "games", "streaming", "unterhaltung", "favoriten"],
        ),
        _ => (
            "Gaming & Late Night",
            "Optimiert für Gaming- & Late-Night-Sessions",
            &["steam", "epic", "battle.net", "battlenet", "ubisoft", "ea app", "riot", "valorant", "counter-strike", "cs2", "minecraft", "fortnite", "cyberpunk", "elden", "gta", "playnite", "xbox", "discord", "obs", "streamlabs", "spotify", "afterburner", "nvidia", "geforce", "adrenalin", "overwolf", "faceit", "fivem", "teamspeak"],
            &["spiele", "games", "gaming", "streaming", "zocken"],
        ),
    }
}

fn fallback_suggestions_for_period(period: &str, label: &str) -> Vec<ContextSuggestionItem> {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let mk = |id: &str, name: &str, path: String| ContextSuggestionItem {
        id: id.into(),
        name: name.into(),
        path,
        is_directory: false,
        source: "system".into(),
        fence_title: None,
        score: 5,
        reason: format!("{}: Schnellstart", label),
        period: period.into(),
        is_system_fallback: true,
    };

    let explorer = mk("ctx-explorer", "Datei-Explorer", format!("{}\\explorer.exe", windir));
    let terminal = mk("ctx-terminal", "Terminal", format!("{}\\System32\\cmd.exe", windir));
    let notepad = mk("ctx-notepad", "Editor / Notizen", format!("{}\\System32\\notepad.exe", windir));
    let calc = mk("ctx-calc", "Rechner", format!("{}\\System32\\calc.exe", windir));
    let taskmgr = mk("ctx-taskmgr", "Task-Manager", format!("{}\\System32\\Taskmgr.exe", windir));
    let settings = mk("ctx-settings", "Windows-Einstellungen", "ms-settings:".into());
    let snipping = mk("ctx-snipping", "Snipping Tool", "ms-screenclip:".into());

    match period {
        "morning" => vec![explorer, notepad, settings, calc, terminal, snipping],
        "work" => vec![explorer, terminal, notepad, calc, snipping, taskmgr],
        "afternoon" => vec![explorer, snipping, notepad, terminal, calc, settings],
        "evening" => vec![explorer, settings, snipping, notepad, taskmgr, calc],
        _ => vec![taskmgr, settings, explorer, snipping, terminal, notepad],
    }
}

pub fn get_context_suggestions(
    dock_items: &[DesktopItemInput],
    fences: &[FenceInput],
    recent_files: &[Value],
    hour: Option<u32>,
) -> ContextSuggestionsResult {
    let numeric_hour = hour.map(|h| h % 24).unwrap_or_else(|| Local::now().hour());
    let period = get_time_period(numeric_hour);
    let (label, base_reason, boost_kws, fence_kws) = period_meta(period);

    struct Candidate {
        id: String,
        name: String,
        path: String,
        is_directory: bool,
        source: String,
        fence_title: Option<String>,
        in_dock: bool,
        is_recent: bool,
    }

    let mut pool: HashMap<String, Candidate> = HashMap::new();
    let mut add_cand = |id: Option<String>,
                        name: String,
                        path: String,
                        is_directory: bool,
                        source: &str,
                        fence_title: Option<String>| {
        if name.is_empty() && path.is_empty() {
            return;
        }
        let key = if !path.is_empty() {
            path.to_lowercase()
        } else {
            name.to_lowercase()
        };
        if let Some(ex) = pool.get_mut(&key) {
            if source == "dock" {
                ex.in_dock = true;
            }
            if source == "recent" {
                ex.is_recent = true;
            }
            if ex.fence_title.is_none() && fence_title.is_some() {
                ex.fence_title = fence_title;
            }
            return;
        }
        let idx = pool.len();
        pool.insert(
            key,
            Candidate {
                id: id.unwrap_or_else(|| format!("ctx-{}-{}", source, idx)),
                name: if name.is_empty() { path.clone() } else { name },
                path,
                is_directory,
                source: source.into(),
                fence_title,
                in_dock: source == "dock",
                is_recent: source == "recent",
            },
        );
    };

    for item in dock_items {
        let p = item.path.clone().unwrap_or_default();
        let n = item.name.clone().unwrap_or_else(|| {
            Path::new(&p)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string()
        });
        add_cand(item.id.clone(), n, p, item.is_directory, "dock", None);
    }

    for fence in fences {
        let ftitle = if fence.title.is_empty() {
            None
        } else {
            Some(fence.title.clone())
        };
        for item in &fence.items {
            let p = item.path.clone().unwrap_or_default();
            let n = item.name.clone().unwrap_or_else(|| {
                Path::new(&p)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string()
            });
            add_cand(item.id.clone(), n, p, item.is_directory, "fence", ftitle.clone());
        }
    }

    for rf in recent_files {
        if let Some(s) = rf.as_str() {
            let n = Path::new(s)
                .file_stem()
                .and_then(|x| x.to_str())
                .unwrap_or(s)
                .to_string();
            add_cand(None, n, s.to_string(), false, "recent", None);
        } else if let Ok(item) = serde_json::from_value::<DesktopItemInput>(rf.clone()) {
            let p = item.path.clone().unwrap_or_default();
            let n = item.name.clone().unwrap_or_else(|| {
                Path::new(&p)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string()
            });
            add_cand(item.id, n, p, item.is_directory, "recent", None);
        }
    }

    let mut scored: Vec<ContextSuggestionItem> = pool
        .into_values()
        .map(|cand| {
            let mut score = 10i32;
            let mut reason = base_reason.to_string();
            let ext = if cand.is_directory {
                String::new()
            } else {
                path_ext_lower(&cand.path)
            };

            if cand.in_dock {
                score += 12;
            }
            if cand.is_recent {
                score += if matches!(period, "work" | "afternoon" | "morning") {
                    22
                } else {
                    10
                };
                reason = "Zuletzt verwendet".into();
            }

            if contains_any_keyword(&cand.name, boost_kws)
                || contains_any_keyword(&cand.path, boost_kws)
            {
                score += 36;
                reason = format!("{}: Häufig genutzt", label);
            }

            if let Some(ft) = &cand.fence_title {
                if contains_any_keyword(ft, fence_kws) {
                    score += 24;
                    reason = format!("Aus Kachel „{}“", ft);
                }
            }

            if period == "gaming"
                && (contains_any_keyword(&cand.name, GAME_KEYWORDS)
                    || GAME_PATHS.iter().any(|p| cand.path.to_lowercase().contains(p))
                    || ext == ".url")
            {
                score += 40;
                reason = "Gaming-Highlight für den Abend".into();
            } else if period == "work"
                && (EXT_DOCS.contains(&ext.as_str())
                    || EXT_PROJECTS.contains(&ext.as_str())
                    || cand.is_directory)
            {
                score += 18;
                if cand.is_directory {
                    reason = "Projekt- & Arbeitsordner".into();
                }
            } else if period == "evening" && EXT_MEDIA.contains(&ext.as_str()) {
                score += 20;
                reason = "Medien für den Feierabend".into();
            } else if period == "work" && contains_any_keyword(&cand.name, GAME_KEYWORDS) {
                score -= 15;
            }

            ContextSuggestionItem {
                id: cand.id,
                name: cand.name,
                path: cand.path,
                is_directory: cand.is_directory,
                source: cand.source,
                fence_title: cand.fence_title,
                score,
                reason,
                period: period.into(),
                is_system_fallback: false,
            }
        })
        .collect();

    scored.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    let mut selected: Vec<ContextSuggestionItem> = scored.into_iter().take(6).collect();
    if selected.len() < 6 {
        let mut keys: HashSet<String> = selected
            .iter()
            .map(|s| {
                if !s.path.is_empty() {
                    s.path.to_lowercase()
                } else {
                    s.name.to_lowercase()
                }
            })
            .collect();
        for fb in fallback_suggestions_for_period(period, label) {
            if selected.len() >= 6 {
                break;
            }
            let k = if !fb.path.is_empty() {
                fb.path.to_lowercase()
            } else {
                fb.name.to_lowercase()
            };
            if keys.insert(k) {
                selected.push(fb);
            }
        }
    }

    ContextSuggestionsResult {
        period: period.into(),
        label: label.into(),
        hour: numeric_hour,
        suggestions: selected,
    }
}

// ============================================================================
// 9. Native Rust Neural German TTS (Gemini HD + Edge WebSocket + LRU Cache)
// ============================================================================

static TTS_LRU_CACHE: Lazy<Mutex<VecDeque<(String, TtsResult)>>> =
    Lazy::new(|| Mutex::new(VecDeque::with_capacity(MAX_TTS_CACHE_ENTRIES)));

fn tts_cache_get(key: &str) -> Option<TtsResult> {
    let mut guard = TTS_LRU_CACHE.lock();
    if let Some(pos) = guard.iter().position(|(k, _)| k == key) {
        if let Some((k, mut v)) = guard.remove(pos) {
            guard.push_back((k, v.clone()));
            v.cached = Some(true);
            return Some(v);
        }
    }
    None
}

fn tts_cache_set(key: String, val: TtsResult) {
    let mut guard = TTS_LRU_CACHE.lock();
    if let Some(pos) = guard.iter().position(|(k, _)| k == &key) {
        guard.remove(pos);
    } else if guard.len() >= MAX_TTS_CACHE_ENTRIES {
        guard.pop_front();
    }
    guard.push_back((key, val));
}

pub fn clean_text_for_speech(raw: &str) -> String {
    // Strip fenced code blocks ```...```
    let mut no_fences = String::with_capacity(raw.len());
    let mut in_fence = false;
    let mut rest = raw;
    while let Some(idx) = rest.find("```") {
        if !in_fence {
            no_fences.push_str(&rest[..idx]);
            no_fences.push(' ');
        }
        in_fence = !in_fence;
        rest = &rest[idx + 3..];
    }
    if !in_fence {
        no_fences.push_str(rest);
    }

    // Strip markdown links [label](url) & images ![alt](url) -> keep label
    let mut no_links = String::with_capacity(no_fences.len());
    let chars: Vec<char> = no_fences.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if (chars[i] == '!' && i + 1 < chars.len() && chars[i + 1] == '[') || chars[i] == '[' {
            let start_bracket = if chars[i] == '!' { i + 1 } else { i };
            if let Some(close_br) = chars[start_bracket + 1..].iter().position(|&c| c == ']') {
                let close_br = start_bracket + 1 + close_br;
                if close_br + 1 < chars.len() && chars[close_br + 1] == '(' {
                    if let Some(close_par) = chars[close_br + 2..].iter().position(|&c| c == ')') {
                        let label: String = chars[start_bracket + 1..close_br].iter().collect();
                        no_links.push_str(&label);
                        i = close_br + 2 + close_par + 1;
                        continue;
                    }
                }
            }
        }
        no_links.push(chars[i]);
        i += 1;
    }

    // Filter out bare URLs token by token & clean markdown/emoji characters
    let mut cleaned_tokens = Vec::new();
    for line in no_links.lines() {
        let stripped_line = line
            .trim_start()
            .trim_start_matches(['-', '•', '▪', '◦', '●', '◆', '▶', '▸', '*', '+'])
            .trim_start();
        for tok in stripped_line.split_whitespace() {
            let low = tok.to_lowercase();
            if low.starts_with("http://") || low.starts_with("https://") || low.starts_with("www.") {
                continue;
            }
            let filtered: String = tok
                .chars()
                .filter(|&c| {
                    let cp = c as u32;
                    let is_emoji = (0x1F300..=0x1FAFF).contains(&cp)
                        || (0x2600..=0x27BF).contains(&cp)
                        || cp == 0xFE0E
                        || cp == 0xFE0F
                        || cp == 0x200D;
                    let is_md = matches!(c, '`' | '*' | '_' | '~' | '#' | '>' | '|');
                    !is_emoji && !is_md
                })
                .collect();
            if !filtered.is_empty() {
                cleaned_tokens.push(filtered);
            }
        }
    }

    let joined = cleaned_tokens.join(" ");
    let mut text = String::with_capacity(joined.len());
    for ch in joined.chars() {
        if matches!(ch, ',' | '.' | ';' | ':' | '!' | '?') && text.ends_with(' ') {
            text.pop();
        }
        text.push(ch);
    }
    let text = text.trim().to_string();

    if text.chars().count() <= MAX_SPEECH_CHARS {
        return text;
    }

    let slice: String = text.chars().take(MAX_SPEECH_CHARS).collect();
    let mut cut_byte = None;
    for (idx, ch) in slice.char_indices() {
        if matches!(ch, '.' | '!' | '?') {
            let next_ok = slice[idx + ch.len_utf8()..]
                .chars()
                .next()
                .map(|n| n.is_whitespace())
                .unwrap_or(true);
            if next_ok && slice[..idx].chars().count() >= 240 {
                cut_byte = Some(idx + ch.len_utf8());
            }
        }
    }
    if let Some(pos) = cut_byte {
        return slice[..pos].trim().to_string();
    }
    if let Some(last_sp) = slice.rfind(' ') {
        if slice[..last_sp].chars().count() >= 400 {
            return slice[..last_sp].trim().to_string();
        }
    }
    slice.trim().to_string()
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn clamp_rate(rate: Option<f64>) -> f64 {
    match rate {
        Some(r) if r.is_finite() => r.clamp(0.7, 1.5),
        _ => 1.0,
    }
}

fn rate_to_edge_percent(rate: f64) -> String {
    let pct = ((rate - 1.0) * 100.0).round() as i32;
    if pct >= 0 {
        format!("+{}%", pct)
    } else {
        format!("{}%", pct)
    }
}

pub fn wrap_pcm_as_wav(
    pcm: &[u8],
    sample_rate: u32,
    num_channels: u16,
    bits_per_sample: u16,
) -> Vec<u8> {
    let data_size = pcm.len() as u32;
    let byte_rate = sample_rate * (num_channels as u32) * ((bits_per_sample / 8) as u32);
    let block_align = num_channels * (bits_per_sample / 8);

    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32.saturating_add(data_size)).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&num_channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

/// Pure-Rust SHA-256 (FIPS 180-4) used to compute Microsoft Edge TTS `Sec-MS-GEC` tokens
/// without requiring any extra crate beyond `Cargo.toml`.
fn sha256_hex_upper(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];

    let bit_len = (input.len() as u64) * 8;
    let mut msg = input.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        hex.push_str(&format!("{:08X}", word));
    }
    hex
}

fn generate_sec_ms_gec() -> String {
    let unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Windows epoch offset (1601-01-01 to 1970-01-01 = 11644473600 seconds)
    let win_secs = unix_secs + 11_644_473_600;
    // Round down to nearest 5 minutes (300s) and convert to 100ns ticks
    let ticks = (win_secs - (win_secs % 300)) * 10_000_000;
    let payload = format!("{}{}", ticks, EDGE_TRUSTED_CLIENT_TOKEN);
    sha256_hex_upper(payload.as_bytes())
}

fn parse_mime_u32_param(mime: &str, key: &str, default: u32) -> u32 {
    let lower = mime.to_lowercase();
    if let Some(pos) = lower.find(&format!("{}=", key)) {
        let rest = &lower[pos + key.len() + 1..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(v) = digits.parse::<u32>() {
            if v > 0 {
                return v;
            }
        }
    }
    default
}

async fn synthesize_gemini_tts(
    text: &str,
    voice_name: &str,
    api_key: &str,
) -> Result<TtsResult, String> {
    let safe_voice = if voice_name.trim().is_empty() {
        DEFAULT_GEMINI_VOICE
    } else {
        voice_name.trim()
    };
    let mut last_err = String::from("Gemini TTS fehlgeschlagen");

    for &model in GEMINI_TTS_MODELS {
        let encoded_model = utf8_percent_encode(model, NON_ALPHANUMERIC).to_string();
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
            encoded_model
        );
        let body = json!({
            "contents": [{ "role": "user", "parts": [{ "text": text }] }],
            "generationConfig": {
                "responseModalities": ["AUDIO"],
                "speechConfig": {
                    "voiceConfig": {
                        "prebuiltVoiceConfig": {
                            "voiceName": safe_voice
                        }
                    }
                }
            }
        });

        match post_json(&url, &[("x-goog-api-key", api_key)], &body, 10).await {
            Ok(data) => {
                let inline = data
                    .get("candidates")
                    .and_then(Value::as_array)
                    .and_then(|c| c.first())
                    .and_then(|c| c.get("content"))
                    .and_then(|c| c.get("parts"))
                    .and_then(Value::as_array)
                    .and_then(|parts| {
                        parts.iter().find_map(|p| {
                            p.get("inlineData").filter(|d| {
                                d.get("data").and_then(Value::as_str).is_some()
                            })
                        })
                    });

                let Some(inline_data) = inline else {
                    last_err = format!("Gemini TTS ({}) returned no audio data", model);
                    continue;
                };

                let raw_mime = inline_data
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("audio/L16;codec=pcm;rate=24000");
                let lower_mime = raw_mime.to_lowercase();
                let raw_b64 = inline_data.get("data").and_then(Value::as_str).unwrap_or("");

                if lower_mime.starts_with("audio/wav")
                    || lower_mime.starts_with("audio/x-wav")
                    || lower_mime.starts_with("audio/mpeg")
                    || lower_mime.starts_with("audio/mp3")
                    || lower_mime.starts_with("audio/ogg")
                    || lower_mime.starts_with("audio/webm")
                {
                    let norm_mime = if lower_mime.starts_with("audio/mp3") {
                        "audio/mpeg".to_string()
                    } else {
                        lower_mime
                            .split(';')
                            .next()
                            .unwrap_or("audio/wav")
                            .trim()
                            .to_string()
                    };
                    return Ok(TtsResult {
                        ok: true,
                        mime_type: Some(norm_mime),
                        audio_base64: Some(raw_b64.to_string()),
                        engine: Some("gemini".into()),
                        voice_id: Some(format!("gemini:{}", safe_voice)),
                        model: Some(model.into()),
                        cached: None,
                        fallback_local: None,
                        error: None,
                    });
                }

                let sample_rate = parse_mime_u32_param(raw_mime, "rate", 24000);
                let num_channels = parse_mime_u32_param(raw_mime, "channels", 1) as u16;
                let pcm_bytes = B64
                    .decode(raw_b64)
                    .map_err(|e| format!("PCM base64 decode error: {}", e))?;
                if pcm_bytes.is_empty() {
                    last_err = format!("Gemini TTS ({}) returned empty PCM buffer", model);
                    continue;
                }
                let wav_bytes = wrap_pcm_as_wav(&pcm_bytes, sample_rate, num_channels, 16);
                return Ok(TtsResult {
                    ok: true,
                    mime_type: Some("audio/wav".into()),
                    audio_base64: Some(B64.encode(&wav_bytes)),
                    engine: Some("gemini".into()),
                    voice_id: Some(format!("gemini:{}", safe_voice)),
                    model: Some(model.into()),
                    cached: None,
                    fallback_local: None,
                    error: None,
                });
            }
            Err(err) => {
                last_err = err;
            }
        }
    }

    Err(last_err)
}

async fn synthesize_edge_ws(
    text: &str,
    edge_voice_name: &str,
    rate: f64,
) -> Result<TtsResult, String> {
    let voice = if edge_voice_name.trim().is_empty() {
        DEFAULT_EDGE_VOICE
    } else {
        edge_voice_name.trim()
    };

    let conn_id = Uuid::new_v4().simple().to_string();
    let req_id = Uuid::new_v4().simple().to_string();
    let gec = generate_sec_ms_gec();
    let gec_ver = format!("1-{}", EDGE_CHROMIUM_FULL_VERSION);

    let ws_url = format!(
        "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?TrustedClientToken={}&Sec-MS-GEC={}&Sec-MS-GEC-Version={}&ConnectionId={}",
        EDGE_TRUSTED_CLIENT_TOKEN, gec, gec_ver, conn_id
    );

    let mut request = ws_url
        .into_client_request()
        .map_err(|e| format!("Edge TTS Request-Fehler: {}", e))?;
    {
        let headers = request.headers_mut();
        headers.insert(
            HeaderName::from_static("origin"),
            HeaderValue::from_static("chrome-extension://jdiccldimpdaibmpdkjnbmgbianbfold"),
        );
        headers.insert(
            HeaderName::from_static("user-agent"),
            HeaderValue::from_static(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36 Edg/130.0.0.0",
            ),
        );
        headers.insert(
            HeaderName::from_static("pragma"),
            HeaderValue::from_static("no-cache"),
        );
        headers.insert(
            HeaderName::from_static("cache-control"),
            HeaderValue::from_static("no-cache"),
        );
    }

    let work = async {
        let (mut ws_stream, _) = tokio_tungstenite::connect_async(request)
            .await
            .map_err(|e| format!("Edge TTS WebSocket-Verbindung fehlgeschlagen: {}", e))?;

        let ts = chrono::Utc::now()
            .format("%a %b %d %Y %H:%M:%S GMT+0000 (Coordinated Universal Time)")
            .to_string();

        let config_msg = format!(
            "X-Timestamp:{}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n{{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundaryEnabled\":\"false\",\"wordBoundaryEnabled\":\"false\"}},\"outputFormat\":\"audio-24khz-48kbitrate-mono-mp3\"}}}}}}}}",
            ts
        );
        ws_stream
            .send(Message::Text(config_msg.into()))
            .await
            .map_err(|e| format!("Edge TTS config send error: {}", e))?;

        let lang = voice
            .split('-')
            .take(2)
            .collect::<Vec<_>>()
            .join("-");
        let lang = if lang.is_empty() { "de-DE".to_string() } else { lang };
        let rate_str = rate_to_edge_percent(rate);
        let escaped = escape_xml(text);
        let ssml = format!(
            "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='{}'><voice name='{}'><prosody pitch='+0Hz' rate='{}' volume='+0%'>{}</prosody></voice></speak>",
            lang, voice, rate_str, escaped
        );
        let ssml_msg = format!(
            "X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{}\r\nPath:ssml\r\n\r\n{}",
            req_id, ts, ssml
        );
        ws_stream
            .send(Message::Text(ssml_msg.into()))
            .await
            .map_err(|e| format!("Edge TTS ssml send error: {}", e))?;

        let mut audio_buf: Vec<u8> = Vec::new();
        while let Some(msg_res) = ws_stream.next().await {
            let msg = msg_res.map_err(|e| format!("Edge TTS read error: {}", e))?;
            match msg {
                Message::Binary(data) => {
                    if data.len() > 2 {
                        let header_len = u16::from_be_bytes([data[0], data[1]]) as usize;
                        let payload_start = 2 + header_len;
                        if payload_start < data.len() {
                            let header_str =
                                String::from_utf8_lossy(&data[2..payload_start.min(data.len())]);
                            if header_str.contains("Path:audio") {
                                audio_buf.extend_from_slice(&data[payload_start..]);
                            }
                        }
                    }
                }
                Message::Text(txt) => {
                    if txt.contains("Path:turn.end") {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }

        let _ = ws_stream.close(None).await;

        if audio_buf.is_empty() {
            return Err("Edge TTS lieferte leeren Audio-Stream".into());
        }

        Ok(TtsResult {
            ok: true,
            mime_type: Some("audio/mpeg".into()),
            audio_base64: Some(B64.encode(&audio_buf)),
            engine: Some("edge".into()),
            voice_id: Some(format!("edge:{}", voice)),
            model: None,
            cached: None,
            fallback_local: None,
            error: None,
        })
    };

    tokio::time::timeout(Duration::from_secs(9), work)
        .await
        .map_err(|_| "Edge TTS Zeitüberschreitung nach 9s".to_string())?
}

async fn synthesize_google_tts_fallback(text: &str) -> Result<TtsResult, String> {
    // Split text into <=180-char chunks so Google TTS returns clean MP3 audio reliably
    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.chars().count() + word.chars().count() + 1 > 180 && !current.is_empty() {
            chunks.push(current.trim().to_string());
            current.clear();
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.trim().is_empty() {
        chunks.push(current.trim().to_string());
    }

    let mut mp3_bytes = Vec::new();
    for chunk in chunks.into_iter().take(4) {
        let q = utf8_percent_encode(&chunk, NON_ALPHANUMERIC).to_string();
        let url = format!(
            "https://translate.google.com/translate_tts?ie=UTF-8&client=tw-ob&tl=de&q={}",
            q
        );
        let resp = HTTP_CLIENT
            .get(&url)
            .timeout(Duration::from_secs(6))
            .header(
                "User-Agent",
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/130.0.0.0 Safari/537.36",
            )
            .send()
            .await
            .map_err(|e| format!("Google TTS Fallback fehlgeschlagen: {}", e))?;
        if !resp.status().is_success() {
            return Err(format!("Google TTS HTTP {}", resp.status().as_u16()));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("Google TTS Lesefehler: {}", e))?;
        mp3_bytes.extend_from_slice(&bytes);
    }

    if mp3_bytes.is_empty() {
        return Err("Google TTS lieferte keine Audio-Daten".into());
    }

    Ok(TtsResult {
        ok: true,
        mime_type: Some("audio/mpeg".into()),
        audio_base64: Some(B64.encode(&mp3_bytes)),
        engine: Some("google-fallback".into()),
        voice_id: Some("edge:de-DE-SeraphinaMultilingualNeural".into()),
        model: None,
        cached: None,
        fallback_local: None,
        error: None,
    })
}

pub async fn synthesize_speech(
    text: &str,
    voice_id: Option<&str>,
    rate: Option<f64>,
    settings: &AiSettings,
) -> TtsResult {
    let clean = clean_text_for_speech(text);
    if clean.is_empty() {
        return TtsResult {
            ok: false,
            mime_type: None,
            audio_base64: None,
            engine: None,
            voice_id: None,
            model: None,
            cached: None,
            fallback_local: Some(false),
            error: Some("Kein sprechbarer Text.".into()),
        };
    }

    let numeric_rate = clamp_rate(rate.or(settings.ai_tts_rate));
    let rate_key = format!("{:.2}", numeric_rate);

    let requested_raw = voice_id
        .or(settings.ai_tts_voice.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("auto");

    let api_key = settings.ai_api_key.as_deref().unwrap_or("").trim();
    let has_gemini_key =
        detect_provider(settings) == "gemini" && api_key.len() > 10;

    let valid_voice = NEURAL_VOICES.iter().any(|v| v.id == requested_raw);
    let resolved_voice = if requested_raw == "auto" {
        if has_gemini_key {
            format!("gemini:{}", DEFAULT_GEMINI_VOICE)
        } else {
            format!("edge:{}", DEFAULT_EDGE_VOICE)
        }
    } else if requested_raw.starts_with("gemini:") {
        if has_gemini_key {
            requested_raw.to_string()
        } else {
            format!("edge:{}", DEFAULT_EDGE_VOICE)
        }
    } else if requested_raw.starts_with("edge:") || valid_voice {
        requested_raw.to_string()
    } else {
        format!("edge:{}", DEFAULT_EDGE_VOICE)
    };

    let primary_key = format!("{}|{}|{}", resolved_voice, rate_key, clean);
    if let Some(hit) = tts_cache_get(&primary_key) {
        return hit;
    }

    let mut errors: Vec<String> = Vec::new();

    // 1. Gemini HD TTS path
    if let Some(gemini_voice) = resolved_voice.strip_prefix("gemini:") {
        if has_gemini_key {
            match synthesize_gemini_tts(&clean, gemini_voice, api_key).await {
                Ok(res) => {
                    tts_cache_set(primary_key, res.clone());
                    return res;
                }
                Err(err) => {
                    errors.push(err);
                }
            }
        }
    }

    // 2. Microsoft Edge Neural WebSocket path
    let edge_voice = resolved_voice
        .strip_prefix("edge:")
        .unwrap_or(DEFAULT_EDGE_VOICE);
    let edge_key = format!("edge:{}|{}|{}", edge_voice, rate_key, clean);
    if edge_key != primary_key {
        if let Some(hit) = tts_cache_get(&edge_key) {
            return hit;
        }
    }

    match synthesize_edge_ws(&clean, edge_voice, numeric_rate).await {
        Ok(res) => {
            tts_cache_set(edge_key, res.clone());
            return res;
        }
        Err(err) => {
            errors.push(err);
            if edge_voice != DEFAULT_EDGE_VOICE {
                let def_key = format!("edge:{}|{}|{}", DEFAULT_EDGE_VOICE, rate_key, clean);
                if let Some(hit) = tts_cache_get(&def_key) {
                    return hit;
                }
                if let Ok(res) = synthesize_edge_ws(&clean, DEFAULT_EDGE_VOICE, numeric_rate).await {
                    tts_cache_set(def_key, res.clone());
                    return res;
                }
            }
        }
    }

    // 3. Fallback to Gemini HD if user explicitly requested Edge but has a Gemini key
    if !resolved_voice.starts_with("gemini:") && has_gemini_key {
        if let Ok(res) = synthesize_gemini_tts(&clean, DEFAULT_GEMINI_VOICE, api_key).await {
            tts_cache_set(primary_key, res.clone());
            return res;
        }
    }

    // 4. Clean Google TTS MP3 fallback so speech ALWAYS succeeds
    match synthesize_google_tts_fallback(&clean).await {
        Ok(res) => {
            tts_cache_set(primary_key, res.clone());
            res
        }
        Err(err) => {
            errors.push(err);
            TtsResult {
                ok: false,
                mime_type: None,
                audio_base64: None,
                engine: None,
                voice_id: None,
                model: None,
                cached: None,
                fallback_local: Some(true),
                error: Some(errors.join(" | ")),
            }
        }
    }
}

#[cfg(test)]
mod april_ai_memory_tests {
    use super::*;

    #[test]
    fn extracts_inline_memories_in_all_markdown_variants() {
        let raw = "Alles klar Ben, mach ich!\n\
                   DP_MEMORY: Der Nutzer heißt Ben\n\
                   - **DP_MEMORY:** Spielt gerne Valorant\n\
                   * **DP_MEMORY: Hat eine RTX 4080**\n\
                   `DP_MEMORY: Trinkt gerne Espresso`\n\
                   DP_ACTION:{\"type\":\"open_app\",\"value\":\"spotify\"}";
        let (clean, mems) = extract_inline_memories(raw);
        assert_eq!(
            mems,
            vec![
                "Der Nutzer heißt Ben",
                "Spielt gerne Valorant",
                "Hat eine RTX 4080",
                "Trinkt gerne Espresso",
            ]
        );
        let (final_text, actions) = extract_inline_actions(&clean);
        assert_eq!(final_text, "Alles klar Ben, mach ich!");
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].action_type, "open_app");
    }

    #[test]
    fn parse_audio_response_extracts_transcript_memories_and_actions() {
        let raw = "TRANSCRIPT: Hey April, merk dir dass ich Ben heiße und öffne Spotify\n\
                   Alles klar Ben, ich öffne Spotify und merke mir deinen Namen!\n\
                   DP_MEMORY: Der Nutzer heißt Ben\n\
                   DP_ACTION:{\"type\":\"open_app\",\"value\":\"spotify\"}";
        let (silent, transcript, answer, actions, memories) = parse_audio_response(raw);
        assert!(!silent);
        assert!(transcript.contains("Ben"));
        assert_eq!(answer, "Alles klar Ben, ich öffne Spotify und merke mir deinen Namen!");
        assert_eq!(actions.len(), 1);
        assert_eq!(memories, vec!["Der Nutzer heißt Ben"]);
    }

    #[test]
    fn system_prompt_injects_long_term_memories() {
        let ctx = AiContext {
            memories: vec![
                "Der Nutzer heißt Ben".into(),
                "Lieblingsspiel: Cyberpunk 2077".into(),
            ],
            ..Default::default()
        };
        let prompt = build_system_prompt(&ctx, false);
        assert!(prompt.contains("=== APRILS LANGZEIT-GEDÄCHTNIS (VERGISS NIEMALS ETWAS HIERVON!) ==="));
        assert!(prompt.contains("- Der Nutzer heißt Ben"));
        assert!(prompt.contains("- Lieblingsspiel: Cyberpunk 2077"));
        assert!(prompt.contains("DP_MEMORY: <kurzer prägnanter Fakt>"));
    }

    #[test]
    fn history_builders_keep_up_to_40_turns() {
        let history: Vec<ChatTurn> = (0..50)
            .map(|i| ChatTurn {
                role: if i % 2 == 0 { "user".into() } else { "assistant".into() },
                text: Some(format!("Turn {i}")),
                content: None,
            })
            .collect();
        let gem = build_gemini_contents(&history, vec![json!({ "text": "Now" })], "Now");
        // 40 history turns + 1 current user turn = 41 contents
        assert_eq!(gem.len(), 41);

        let oai = build_openai_messages("sys", &history, json!("Now"), "Now");
        // 1 system + 40 history turns + 1 current user = 42 messages
        assert_eq!(oai.len(), 42);
    }

    #[test]
    fn local_assistant_saves_and_recalls_memories() {
        let empty_ctx = AiContext::default();
        let r1 = run_local_assistant("Merk dir, dass ich gerne Lo-Fi höre", &empty_ctx);
        assert!(r1.answer.contains("Hab ich mir dauerhaft gemerkt"));
        assert_eq!(r1.memories_saved, vec!["Ich gerne Lo-Fi höre"]);

        let r2 = run_local_assistant("Ich heiße Ben", &empty_ctx);
        assert!(r2.answer.contains("Hab ich mir dauerhaft gemerkt"));
        assert_eq!(r2.memories_saved, vec!["Der Nutzer heißt Ben"]);

        let loaded_ctx = AiContext {
            memories: vec!["Der Nutzer heißt Ben".into(), "Mag dunkle Themes".into()],
            ..Default::default()
        };
        let r3 = run_local_assistant("Was weißt du über mich?", &loaded_ctx);
        assert!(r3.answer.contains("Der Nutzer heißt Ben"));
        assert!(r3.answer.contains("Mag dunkle Themes"));
        assert!(r3.action.is_none());

        let r4 = run_local_assistant("Zeig mein Gedächtnis", &loaded_ctx);
        assert!(r4.answer.contains("Der Nutzer heißt Ben"));
        assert!(r4.action.is_none());
    }
}
