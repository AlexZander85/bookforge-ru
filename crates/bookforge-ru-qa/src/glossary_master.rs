//! Loader & `rumorph` quality filter for the user's existing
//! `ULTIMATE_GLOSSARY.csv` (315,766 EN→RU rows with genre tags
//! `::lit`, `::sci`, `::biz`, `::pub`, `::gen`).
//!
//! Filters out noisy rows discovered during audit:
//! - Cyrillic `en_term` entries
//! - Date/version boilerplate (`30 august`, `1985 version`, `2002 season`)
//! - Broken Russian adjective-noun agreement (`новый актера`, `второй сутки`)
//!   verified via `rumorph`.

use crate::morph_qa::MorphEngine;
use regex::Regex;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::LazyLock;

static CYR_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[А-Яа-яЁё]").expect("regex"));
static DATE_NOISE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\d{1,4}\s*(?:january|february|march|april|may|june|july|august|september|october|november|december|version|season|project|year|года)\b|\b\d{2}\.\d{2}\.\d{4}\b")
        .expect("regex")
});

#[derive(Debug, Clone)]
pub struct MasterGlossaryEntry {
    pub en_term: String,
    pub ru_options: String,
    pub score: f64,
}

#[derive(Debug, Clone, Default)]
pub struct MasterGlossaryStats {
    pub total_rows: usize,
    pub kept_rows: usize,
    pub dropped_cyr_en: usize,
    pub dropped_date_noise: usize,
    pub dropped_bad_agreement: usize,
}

pub struct MasterGlossary {
    entries: HashMap<String, MasterGlossaryEntry>,
    pub stats: MasterGlossaryStats,
}

impl MasterGlossary {
    pub fn load_csv(
        path: &Path,
        min_score: f64,
        genre_tag: &str,
        morph: Option<&MorphEngine>,
    ) -> Result<Self, std::io::Error> {
        let file = File::open(path)?;
        let reader = BufReader::new(file);
        let mut entries = HashMap::new();
        let mut stats = MasterGlossaryStats::default();

        for (line_idx, line_res) in reader.lines().enumerate() {
            let line = line_res?;
            if line_idx == 0 || line.trim().is_empty() {
                continue;
            }
            stats.total_rows += 1;
            let Some((en, ru_opts, score_str)) = parse_csv_row3(&line) else {
                continue;
            };
            let en = en.trim();
            if en.is_empty() {
                continue;
            }
            if CYR_RE.is_match(en) {
                stats.dropped_cyr_en += 1;
                continue;
            }
            if DATE_NOISE_RE.is_match(en) {
                stats.dropped_date_noise += 1;
                continue;
            }
            let score = score_str.trim().parse::<f64>().unwrap_or(0.0);
            if score < min_score {
                continue;
            }
            if let Some(m) = morph {
                let best = select_best_term(&ru_opts, genre_tag);
                if !best.is_empty() && !m.ru_phrase_has_valid_agreement(&best) {
                    stats.dropped_bad_agreement += 1;
                    continue;
                }
            }
            entries.insert(
                en.to_lowercase(),
                MasterGlossaryEntry {
                    en_term: en.to_string(),
                    ru_options: ru_opts,
                    score,
                },
            );
            stats.kept_rows += 1;
        }
        Ok(Self { entries, stats })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn lookup(&self, en_term: &str, genre_tag: &str) -> Option<String> {
        let entry = self.entries.get(&en_term.trim().to_lowercase())?;
        let selected = select_best_term(&entry.ru_options, genre_tag);
        if selected.is_empty() {
            None
        } else {
            Some(selected)
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &MasterGlossaryEntry> {
        self.entries.values()
    }
}

/// Port of `GlossaryManager._select_best_term` (`glossary_manager.py`).
pub fn select_best_term(options_str: &str, genre_tag: &str) -> String {
    let mut candidates: HashMap<&str, &str> = HashMap::new();
    let mut first_clean = "";
    for raw in options_str.split(" || ") {
        let v = raw.trim();
        if v.is_empty() {
            continue;
        }
        if let Some((term, tag)) = v.split_once("::") {
            let t = term.trim();
            candidates.entry(tag.trim()).or_insert(t);
            if first_clean.is_empty() {
                first_clean = t;
            }
        } else {
            candidates.entry("gen").or_insert(v);
            if first_clean.is_empty() {
                first_clean = v;
            }
        }
    }
    for tag in [genre_tag, "gen", "pub"] {
        if let Some(t) = candidates.get(tag) {
            return (*t).to_string();
        }
    }
    first_clean.to_string()
}

fn parse_csv_row3(line: &str) -> Option<(String, String, String)> {
    let mut fields = Vec::with_capacity(3);
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                fields.push(std::mem::take(&mut cur));
                if fields.len() == 2 {
                    cur.extend(chars);
                    break;
                }
            }
            _ => cur.push(c),
        }
    }
    fields.push(cur);
    if fields.len() < 3 {
        return None;
    }
    Some((fields[0].clone(), fields[1].clone(), fields[2].clone()))
}
