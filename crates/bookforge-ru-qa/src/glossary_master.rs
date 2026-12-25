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
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use regex::Regex;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::{Arc, LazyLock};

#[cfg(feature = "embed-glossary")]
const EMBEDDED_MASTER_GLOSSARY_GZ: &[u8] = include_bytes!("../../../models/master_glossary.tsv.gz");

pub fn has_embedded_glossary() -> bool {
    cfg!(feature = "embed-glossary")
}

pub fn embedded_glossary_byte_len() -> usize {
    #[cfg(feature = "embed-glossary")]
    {
        EMBEDDED_MASTER_GLOSSARY_GZ.len()
    }
    #[cfg(not(feature = "embed-glossary"))]
    {
        0
    }
}

static CYR_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[А-Яа-яЁё]").expect("regex"));
static DATE_NOISE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\d{1,4}\s*(?:january|february|march|april|may|june|july|august|september|october|november|december|version|season|project|year|года)\b|\b\d{2}\.\d{2}\.\d{4}\b")
        .expect("regex")
});
static EN_FRAGMENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r##"^('s\b|['\-/+$€£%&:;,\.\(\)\[\]!"#<>]|\s)"##).expect("regex"));
static RU_OPTION_JUNK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"/|(?i)[a-z]{2,}").expect("regex"));

#[derive(Debug, Clone)]
pub struct MasterGlossaryEntry {
    pub en_term: Arc<str>,
    pub ru_options: Arc<str>,
    pub score: f64,
}

#[derive(Debug, Clone, Default)]
pub struct MasterGlossaryStats {
    pub total_rows: usize,
    pub kept_rows: usize,
    pub dropped_cyr_en: usize,
    pub dropped_date_noise: usize,
    pub dropped_fragment_noise: usize,
    pub dropped_bad_agreement: usize,
}

pub struct MasterGlossary {
    /// F62: keys and values share compact `Arc<str>` storage instead of two
    /// owning `String` buffers per entry (saves ~8-16 bytes of header plus
    /// duplication per row across ~160k rows).
    entries: HashMap<Arc<str>, MasterGlossaryEntry>,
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
            if EN_FRAGMENT_RE.is_match(en) {
                stats.dropped_fragment_noise += 1;
                continue;
            }
            let score = score_str.trim().parse::<f64>().unwrap_or(0.0);
            if score < min_score {
                continue;
            }
            let cleaned_opts = if let Some(m) = morph {
                let mut kept_opts = Vec::new();
                for raw in ru_opts.split(" || ") {
                    let v = raw.trim();
                    if v.is_empty() {
                        continue;
                    }
                    let (term, _tag) = v.split_once("::").unwrap_or((v, "gen"));
                    let t = term.trim();
                    if t.is_empty() || RU_OPTION_JUNK_RE.is_match(t) {
                        continue;
                    }
                    if !m.ru_phrase_has_valid_agreement(t) {
                        continue;
                    }
                    kept_opts.push(v);
                }
                if kept_opts.is_empty() {
                    stats.dropped_bad_agreement += 1;
                    continue;
                }
                kept_opts.join(" || ")
            } else {
                let _ = genre_tag;
                ru_opts
            };
            let key: Arc<str> = Arc::from(en.to_lowercase());
            entries.insert(
                key,
                MasterGlossaryEntry {
                    en_term: Arc::from(en),
                    ru_options: Arc::from(cleaned_opts),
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

    /// F62 approximate live heap + table footprint of the loaded glossary.
    /// No RSS measurement is claimed here; callers/tests use this compact
    /// structural estimate (Arc headers + string payloads + table slots).
    pub fn estimated_memory_bytes(&self) -> usize {
        let table = self.entries.capacity()
            * (std::mem::size_of::<Arc<str>>() + std::mem::size_of::<MasterGlossaryEntry>());
        let payload: usize = self
            .entries
            .values()
            .map(|entry| entry.en_term.len() + entry.ru_options.len())
            .sum();
        table + payload
    }

    pub fn lookup(&self, en_term: &str, genre_tag: &str) -> Option<String> {
        let key = en_term.trim().to_lowercase();
        let entry = self.entries.get(key.as_str())?;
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

    /// Match glossary EN terms in `text` using one Aho-Corasick pass with
    /// strict word boundaries (`land` never matches `island`, `plan` never
    /// matches `planet`). Returns lowercase matched EN terms (`F65`).
    pub fn matched_terms_in_text(&self, text: &str) -> std::collections::HashSet<String> {
        use aho_corasick::{AhoCorasickBuilder, MatchKind};
        let mut keys: Vec<&str> = self.entries.keys().map(|k| &**k).collect();
        keys.sort_unstable();
        if keys.is_empty() {
            return std::collections::HashSet::new();
        }
        let ac = match AhoCorasickBuilder::new()
            .ascii_case_insensitive(true)
            .match_kind(MatchKind::Standard)
            .build(&keys)
        {
            Ok(a) => a,
            Err(_) => return std::collections::HashSet::new(),
        };
        let mut matched = std::collections::HashSet::new();
        for m in ac.find_iter(text) {
            let start = m.start();
            let end = m.end();
            let prev_alnum = text[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric());
            let next_alnum = text[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric());
            if prev_alnum || next_alnum {
                continue;
            }
            matched.insert(keys[m.pattern().as_usize()].to_string());
        }
        matched
    }

    /// Write a pre-cleaned glossary as sorted, compact, gzip-compressed TSV
    /// (`en_term\tru_options\tscore`), keeping all genre tags intact.
    pub fn write_tsv_gz(&self, out_path: &Path) -> Result<usize, std::io::Error> {
        let mut rows: Vec<&MasterGlossaryEntry> = self.entries.values().collect();
        rows.sort_by_key(|a| a.en_term.to_lowercase());
        let file = File::create(out_path)?;
        let mut encoder = GzEncoder::new(file, Compression::best());
        for row in &rows {
            let en = row.en_term.replace(['\t', '\r', '\n'], " ");
            let ru = row.ru_options.replace(['\t', '\r', '\n'], " ");
            writeln!(encoder, "{en}\t{ru}\t{:.3}", row.score)?;
        }
        encoder.finish()?;
        Ok(rows.len())
    }

    /// Load a pre-cleaned gzip-compressed TSV produced by [`Self::write_tsv_gz`].
    pub fn load_tsv_gz_bytes(
        bytes: &[u8],
        min_score: f64,
        _genre_tag: &str,
        morph: Option<&MorphEngine>,
    ) -> Result<Self, std::io::Error> {
        let reader = BufReader::new(GzDecoder::new(bytes));
        let mut entries = HashMap::new();
        let mut stats = MasterGlossaryStats::default();
        for line_res in reader.lines() {
            let line = line_res?;
            if line.is_empty() {
                continue;
            }
            stats.total_rows += 1;
            let mut parts = line.splitn(3, '\t');
            let (Some(en), Some(ru_opts), Some(score_str)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let score = score_str.trim().parse::<f64>().unwrap_or(0.0);
            if score < min_score {
                continue;
            }
            if let Some(m) = morph {
                let mut kept = Vec::new();
                for raw in ru_opts.split(" || ") {
                    let v = raw.trim();
                    if v.is_empty() {
                        continue;
                    }
                    let (term, _tag) = v.split_once("::").unwrap_or((v, "gen"));
                    let t = term.trim();
                    if t.is_empty() || RU_OPTION_JUNK_RE.is_match(t) {
                        continue;
                    }
                    if !m.ru_phrase_has_valid_agreement(t) {
                        continue;
                    }
                    kept.push(v);
                }
                if kept.is_empty() {
                    stats.dropped_bad_agreement += 1;
                    continue;
                }
                let key: Arc<str> = Arc::from(en.to_lowercase());
                entries.insert(
                    key,
                    MasterGlossaryEntry {
                        en_term: Arc::from(en),
                        ru_options: Arc::from(kept.join(" || ")),
                        score,
                    },
                );
                stats.kept_rows += 1;
                continue;
            }
            let key: Arc<str> = Arc::from(en.to_lowercase());
            entries.insert(
                key,
                MasterGlossaryEntry {
                    en_term: Arc::from(en),
                    ru_options: Arc::from(ru_opts),
                    score,
                },
            );
            stats.kept_rows += 1;
        }
        Ok(Self { entries, stats })
    }

    #[cfg(feature = "embed-glossary")]
    pub fn load_embedded(min_score: f64, genre_tag: &str) -> Result<Self, std::io::Error> {
        Self::load_tsv_gz_bytes(EMBEDDED_MASTER_GLOSSARY_GZ, min_score, genre_tag, None)
    }
}

/// Port of `GlossaryManager._select_best_term` (`glossary_manager.py`).
pub fn select_best_term(options_str: &str, genre_tag: &str) -> String {
    select_best_term_strict(options_str, genre_tag, false)
}

/// Domain-aware selector: when `strict == true`, returns ONLY an option whose
/// tag matches `genre_tag` exactly (prevents `::biz`/`::sci`/`::gen` terms from
/// leaking into literary fiction `::lit`, and vice versa).
pub fn select_best_term_strict(options_str: &str, genre_tag: &str, strict: bool) -> String {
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
    if strict {
        return candidates
            .get(genre_tag)
            .map(|t| (*t).to_string())
            .unwrap_or_default();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tsv_gz_roundtrip_preserves_genre_tags_and_filters_by_score() {
        let mut entries = HashMap::new();
        entries.insert(
            Arc::from("airlock"),
            MasterGlossaryEntry {
                en_term: Arc::from("airlock"),
                ru_options: Arc::from("шлюзовая камера::sci || шлюз::lit || тамбур::gen"),
                score: 0.92,
            },
        );
        entries.insert(
            Arc::from("weak"),
            MasterGlossaryEntry {
                en_term: Arc::from("weak"),
                ru_options: Arc::from("слабый::gen"),
                score: 0.72,
            },
        );
        let original = MasterGlossary {
            entries,
            stats: MasterGlossaryStats::default(),
        };
        let tmp = std::env::temp_dir().join("bookforge_glossary_roundtrip_test.tsv.gz");
        let written = original.write_tsv_gz(&tmp).expect("write tsv gz");
        assert_eq!(written, 2);
        let bytes = std::fs::read(&tmp).expect("read tsv gz");
        let _ = std::fs::remove_file(&tmp);

        let loaded =
            MasterGlossary::load_tsv_gz_bytes(&bytes, 0.85, "lit", None).expect("load tsv gz");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.lookup("airlock", "lit").as_deref(), Some("шлюз"));
        assert_eq!(
            loaded.lookup("airlock", "sci").as_deref(),
            Some("шлюзовая камера")
        );
        assert_eq!(loaded.lookup("weak", "lit"), None);
        assert_eq!(
            select_best_term_strict("термин::sci || термин::gen", "lit", true),
            ""
        );
        assert_eq!(
            select_best_term_strict("образ::lit || термин::sci", "lit", true),
            "образ"
        );
    }

    #[test]
    fn agreement_catches_ordinal_and_noun_noun_stubs() {
        let morph = MorphEngine::bundled().expect("morph");
        assert!(!morph.ru_phrase_has_valid_agreement("25-й заседание"));
        assert!(!morph.ru_phrase_has_valid_agreement("5-й версия"));
        assert!(!morph.ru_phrase_has_valid_agreement("500летний годовщина"));
        assert!(!morph.ru_phrase_has_valid_agreement("миллиард доллар"));
        assert!(!morph.ru_phrase_has_valid_agreement("номер телефон"));
        assert!(morph.ru_phrase_has_valid_agreement("десятый век"));
        assert!(morph.ru_phrase_has_valid_agreement("10-й век"));
        assert!(morph.ru_phrase_has_valid_agreement("миллиард долларов"));
        assert!(morph.ru_phrase_has_valid_agreement("номер телефона"));
        assert!(morph.ru_phrase_has_valid_agreement("планета Земля"));
    }
}

#[cfg(test)]
mod wave4_tests {
    use super::*;

    #[test]
    fn f13_rejects_leading_punctuation_and_bad_three_word_rows() {
        let tmp = std::env::temp_dir().join("bookforge_glossary_f13_test.csv");
        let csv = "en,ru,score\n# american day,#американский день,0.95\n100 woman,сотня женщина::lit,0.95\nfirst woman,самый первый женщина::lit,0.95\npart water,часть вода::lit,0.95\nclean term,чистый термин::lit,0.95\n";
        std::fs::write(&tmp, csv).expect("write csv");
        let morph = MorphEngine::bundled().expect("morph");
        let mg = MasterGlossary::load_csv(&tmp, 0.70, "lit", Some(&morph)).expect("load csv");
        let _ = std::fs::remove_file(&tmp);
        assert!(mg.lookup("clean term", "lit").is_some());
        assert!(mg.lookup("# american day", "lit").is_none());
        assert!(mg.lookup("100 woman", "lit").is_none());
        assert!(mg.lookup("first woman", "lit").is_none());
        assert!(mg.lookup("part water", "lit").is_none());
        assert_eq!(mg.stats.kept_rows, 1);
    }

    #[test]
    fn f62_glossary_entries_use_compact_arc_storage() {
        assert!(
            std::mem::size_of::<MasterGlossaryEntry>()
                < std::mem::size_of::<(String, String, f64)>()
        );
        let mut entries = HashMap::new();
        entries.insert(
            Arc::from("airlock"),
            MasterGlossaryEntry {
                en_term: Arc::from("airlock"),
                ru_options: Arc::from("шлюз::lit"),
                score: 0.9,
            },
        );
        let mg = MasterGlossary {
            entries,
            stats: MasterGlossaryStats::default(),
        };
        assert!(mg.estimated_memory_bytes() >= "airlock".len() + "шлюз::lit".len());
    }

    #[test]
    fn f65_matched_terms_in_text_respects_word_boundaries() {
        let mut entries = HashMap::new();
        for (en, ru) in [("plan", "план"), ("land", "земля")] {
            entries.insert(
                Arc::from(en),
                MasterGlossaryEntry {
                    en_term: Arc::from(en),
                    ru_options: Arc::from(format!("{ru}::lit")),
                    score: 0.9,
                },
            );
        }
        let mg = MasterGlossary {
            entries,
            stats: MasterGlossaryStats::default(),
        };
        let matched = mg.matched_terms_in_text("The planet and the island were far away.");
        assert!(matched.is_empty(), "substrings must not match: {matched:?}");
        let matched = mg.matched_terms_in_text("The plan for the land.");
        assert!(matched.contains("plan"));
        assert!(matched.contains("land"));
    }
}
