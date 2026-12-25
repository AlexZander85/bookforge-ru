//! Importer & normalizer for our existing `d:\translator\new\output\**\*_bible.json`
//! files (`_normalize_bible_data` ported from `book_translator.py`).
//! Preserves `narrative_voice`, `name_rules`, `term_rules`, character genders,
//! speech patterns, and series continuity across all 8 verified Bibles.

use crate::prompts_ru::{format_character_gender_ru, normalize_gender};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LegacyCharacter {
    pub name_en: String,
    pub name_ru: String,
    pub gender: Option<String>,
    pub speech: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LegacyBible {
    pub genre: String,
    pub subgenres: Vec<String>,
    pub narrative_voice: String,
    pub style_note: String,
    pub name_rules: Vec<(String, String)>,
    pub term_rules: Vec<(String, String)>,
    /// Unstructured prose guidelines (kept so nothing from legacy Bibles is dropped).
    pub raw_name_rules: Vec<String>,
    pub raw_term_rules: Vec<String>,
    pub characters: Vec<LegacyCharacter>,
}

impl LegacyBible {
    pub fn load_json(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let val: Value =
            serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", path.display()))?;
        Ok(from_value(&val))
    }

    pub fn characters_prompt_block(&self) -> String {
        let lines: Vec<String> = self
            .characters
            .iter()
            .filter_map(|c| {
                let g = c.gender.as_deref()?;
                format_character_gender_ru(&c.name_ru, g)
            })
            .collect();
        if lines.is_empty() {
            String::new()
        } else {
            format!("<characters>\n{}\n</characters>", lines.join("\n"))
        }
    }

    pub fn glossary_pairs(&self) -> Vec<(String, String)> {
        let mut out = Vec::with_capacity(self.name_rules.len() + self.term_rules.len());
        out.extend(self.name_rules.iter().cloned());
        out.extend(self.term_rules.iter().cloned());
        out
    }
}

fn clean_term_value(v: &str) -> String {
    let s = v.trim();
    if let Some(pos) = s.rfind(" (") {
        let tail = &s[pos + 2..];
        if let Some(inner) = tail.strip_suffix(')') {
            let trimmed = inner.trim();
            if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii()) {
                return s[..pos].trim().to_string();
            }
        }
    }
    s.to_string()
}

fn parse_rule_pair(raw: &str) -> Option<(String, String)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    for sep in [" → ", " -> ", " => ", ": ", " = "] {
        if let Some((en, ru)) = s.split_once(sep) {
            let en = en.trim();
            let ru = clean_term_value(ru);
            if !en.is_empty() && !ru.is_empty() {
                return Some((en.to_string(), ru));
            }
        }
    }
    None
}

fn parse_rules_field(val: Option<&Value>) -> (Vec<(String, String)>, Vec<String>) {
    match val {
        Some(Value::Object(map)) => {
            let pairs = map
                .iter()
                .filter_map(|(k, v)| {
                    let ru = v.as_str().map(clean_term_value)?;
                    if k.trim().is_empty() || ru.is_empty() {
                        None
                    } else {
                        Some((k.trim().to_string(), ru))
                    }
                })
                .collect();
            (pairs, Vec::new())
        }
        Some(Value::Array(arr)) => {
            let mut pairs = Vec::new();
            let mut raw = Vec::new();
            for item in arr {
                let Some(s) = item.as_str() else { continue };
                if let Some(pair) = parse_rule_pair(s) {
                    pairs.push(pair);
                } else if !s.trim().is_empty() {
                    raw.push(s.trim().to_string());
                }
            }
            (pairs, raw)
        }
        _ => (Vec::new(), Vec::new()),
    }
}

pub fn from_value(val: &Value) -> LegacyBible {
    let obj = match val.as_object() {
        Some(o) => o,
        None => return LegacyBible::default(),
    };

    let get_str = |k: &str| {
        obj.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };

    let subgenres = obj
        .get("subgenres")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let characters = obj
        .get("characters")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let c = item.as_object()?;
                    let str_of = |keys: &[&str]| {
                        keys.iter()
                            .find_map(|k| c.get(*k).and_then(Value::as_str))
                            .unwrap_or("")
                            .trim()
                            .to_string()
                    };
                    let name_en = str_of(&["name_en", "en", "name"]);
                    let name_ru = str_of(&["name_ru", "ru"]);
                    if name_en.is_empty() && name_ru.is_empty() {
                        return None;
                    }
                    let raw_gender = str_of(&["gender", "sex", "pronouns"]);
                    let gender = normalize_gender(&raw_gender).map(str::to_string);
                    let speech = str_of(&["speech", "speech_patterns", "voice", "notes"]);
                    Some(LegacyCharacter {
                        name_en,
                        name_ru,
                        gender,
                        speech,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let (name_rules, raw_name_rules) = parse_rules_field(obj.get("name_rules"));
    let (term_rules, raw_term_rules) = parse_rules_field(obj.get("term_rules"));

    LegacyBible {
        genre: get_str("genre"),
        subgenres,
        narrative_voice: get_str("narrative_voice"),
        style_note: get_str("style_note"),
        name_rules,
        term_rules,
        raw_name_rules,
        raw_term_rules,
        characters,
    }
}
