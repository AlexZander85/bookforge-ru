//! Pure-Rust EN/RU NLP powered by SergeyShk crates:
//! - `anyseg` (0.7): fast EN & RU tokenization and sentence splitting
//! - `rumorph` (0.8, bundled OpenCorpora + Wiktionary): unknown Russian words,
//!   lemmas, UD features, case coherence, inflected glossary matching
//! - `enmorph` (0.1, bundled): EN lemmas/POS for term & gender checks
//! - `aho-corasick` (1.1): fast multi-term alias matching (`BookCraft-LLM-rs`)

use aho_corasick::{AhoCorasickBuilder, MatchKind};
use anyseg::Segmenter;
use regex::Regex;
use rumorph::{Dictionary as RuDict, Source as RuSource};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

pub(crate) static CYR_WORD_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?u)[\p{Cyrillic}]+").expect("valid regex"));
pub(crate) static WORD_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?u)[^\W\d_]+").expect("valid regex"));
static ORDINAL_PAIR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?iu)^\s*\d+\s*-?\s*(й|ый|ий|ой|ая|яя|ое|ее|ые|ие|го|ого|его|му|ому|ему|м|ом|ем|ым|им|ую|юю|ей|ых|их|ыми|ими|летний|летняя|летнее|летние|летнего|летней|летних)\s+([а-яё]+)\s*$",
    )
    .expect("valid regex")
});
const GENITIVE_HEAD_NOUNS: &[&str] = &[
    "сотня",
    "дюжина",
    "десяток",
    "половина",
    "рост",
    "база",
    "тысяча",
    "миллион",
    "миллиард",
    "триллион",
    "пара",
    "группа",
    "часть",
    "номер",
    "код",
    "уровень",
    "тип",
    "вид",
    "форма",
    "размер",
    "цвет",
    "срок",
    "период",
    "конец",
    "начало",
    "центр",
    "край",
    "угол",
    "сторона",
    "глава",
    "член",
    "автор",
    "директор",
    "министр",
    "президент",
    "король",
    "королева",
    "сын",
    "дочь",
    "отец",
    "мать",
    "брат",
    "сестра",
    "друг",
    "враг",
    "число",
    "количество",
    "сумма",
    "цена",
    "стоимость",
    "объем",
    "объём",
    "площадь",
    "скорость",
    "температура",
    "давление",
    "сила",
    "власть",
    "право",
    "история",
    "теория",
    "система",
    "процесс",
    "проблема",
    "вопрос",
    "ответ",
    "результат",
    "причина",
    "цель",
    "метод",
    "способ",
    "средство",
    "инструмент",
    "источник",
    "признак",
    "символ",
    "пример",
    "модель",
    "план",
    "проект",
    "программа",
    "закон",
    "правило",
    "условие",
    "порядок",
    "структура",
    "функция",
    "роль",
    "значение",
    "смысл",
    "название",
    "заголовок",
    "курс",
    "цена",
    "доля",
    "повод",
    "случай",
    "время",
    "сезон",
    "выпуск",
    "версия",
    "год",
    "день",
    "месяц",
    "неделя",
    "час",
    "минута",
    "секунда",
];

pub struct MorphEngine {
    ru_dict: RuDict,
    en_dict: enmorph::Dictionary,
    ru_seg: Segmenter,
    en_seg: Segmenter,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RhythmStats {
    pub sentence_count: usize,
    pub avg_words: f64,
    pub std_words: f64,
    /// `None` when fewer than 4 sentences are available (`LIT-10`/`F45`).
    pub rhythm_score: Option<f64>,
    /// True when 3+ consecutive sentences are within ±2 words (`LIT-10`).
    pub monotonous_run: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlossaryCheckResult {
    pub expected: usize,
    pub matched: usize,
    pub missing: Vec<String>,
    pub rescued_by_lemma: Vec<String>,
}

impl MorphEngine {
    /// Load bundled OpenCorpora/Wiktionary RU + EN dictionaries (~5 ms each)
    /// and `anyseg` EN/RU segmenters. Zero Python, zero external files.
    pub fn bundled() -> Result<Self, String> {
        let ru_dict = RuDict::bundled().map_err(|e| format!("rumorph bundled load failed: {e}"))?;
        let en_dict = enmorph::Dictionary::bundled()
            .map_err(|e| format!("enmorph bundled load failed: {e}"))?;
        let ru_seg = Segmenter::new("ru").map_err(|e| format!("anyseg ru load failed: {e}"))?;
        let en_seg = Segmenter::new("en").map_err(|e| format!("anyseg en load failed: {e}"))?;
        Ok(Self {
            ru_dict,
            en_dict,
            ru_seg,
            en_seg,
        })
    }

    pub fn ru_dict(&self) -> &RuDict {
        &self.ru_dict
    }

    pub fn en_dict(&self) -> &enmorph::Dictionary {
        &self.en_dict
    }

    pub fn split_sentences_en(&self, text: &str) -> Vec<String> {
        self.en_seg
            .sentenize(text)
            .into_iter()
            .map(|span| span.slice(text).trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }

    pub fn split_sentences_ru(&self, text: &str) -> Vec<String> {
        self.ru_seg
            .sentenize(text)
            .into_iter()
            .map(|span| span.slice(text).trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }

    /// Accurate sentence counts for `Biga73`-style count-guided semantic judge.
    pub fn count_sentences_en(&self, text: &str) -> usize {
        self.split_sentences_en(text).len()
    }

    pub fn count_sentences_ru(&self, text: &str) -> usize {
        self.split_sentences_ru(text).len()
    }

    /// Port of `gtsulaia09/bookReader`'s `unknown_russian_words()` backed by
    /// `rumorph` (OpenCorpora + Wiktionary) instead of slow Python `pymorphy3`.
    /// Catches LLM typos and invented non-words (`кряхтял`, `окрыпляла`, `лодкака`).
    pub fn unknown_russian_words(&self, text: &str, allowed: &HashSet<String>) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for m in CYR_WORD_TOKEN.find_iter(text) {
            let w = m.as_str();
            // Skip capitalized tokens (proper names, sentence starts) and short tokens.
            if w.chars().count() < 4 || !w.chars().all(char::is_lowercase) {
                continue;
            }
            // Skip hyphenated fragments (`по-моему` / `что-то`).
            let prev_hyphen = text[..m.start()].ends_with('-');
            let next_hyphen = text[m.end()..].starts_with('-');
            if prev_hyphen || next_hyphen {
                continue;
            }
            if allowed.contains(w) || seen.contains(w) || self.matches_allowed_ru_word(w, allowed) {
                continue;
            }
            // Check exact form and `ё → е` fallback.
            let known = self.is_known_ru_word(w)
                || (w.contains('ё') && self.is_known_ru_word(&w.replace('ё', "е")));
            if !known {
                seen.insert(w.to_string());
                out.push(w.to_string());
            }
        }
        out
    }

    pub fn is_known_ru_word(&self, word: &str) -> bool {
        self.ru_dict
            .analyze(word)
            .into_iter()
            .any(|p| p.source == RuSource::Dictionary)
    }

    /// Match an inflected RU form against an allowlist entry by `rumorph` lemma
    /// or — for invented non-dictionary terms >= 5 chars (`медрей` ↔ `медрея`) —
    /// by shared stem prefix.
    pub fn matches_allowed_ru_word(&self, word: &str, allowed: &HashSet<String>) -> bool {
        let w = normalize_yo(&word.trim().to_lowercase());
        if w.is_empty() {
            return true;
        }
        if allowed.contains(&w) {
            return true;
        }
        let w_lemmas: Vec<String> = self
            .ru_dict
            .analyze(&w)
            .into_iter()
            .map(|p| normalize_yo(&p.lemma.to_lowercase()))
            .collect();
        if w_lemmas.iter().any(|l| allowed.contains(l)) {
            return true;
        }
        for entry in allowed {
            let e = normalize_yo(&entry.trim().to_lowercase());
            if e.chars().count() < 4 || self.is_known_ru_word(&e) {
                continue;
            }
            let stem = trim_ru_ending(&e);
            if stem.chars().count() >= 4 && w.starts_with(stem) {
                return true;
            }
        }
        false
    }

    pub fn ru_lemmas(&self, text: &str) -> Vec<String> {
        WORD_TOKEN_RE
            .find_iter(text)
            .map(|m| {
                let w = normalize_yo(&m.as_str().to_lowercase());
                self.ru_dict
                    .analyze(&w)
                    .into_iter()
                    .next()
                    .map(|p| normalize_yo(&p.lemma.to_lowercase()))
                    .unwrap_or(w)
            })
            .collect()
    }

    /// EN token lemmas from bundled `enmorph` (top analysis per token).
    pub fn en_lemmas(&self, text: &str) -> Vec<String> {
        WORD_TOKEN_RE
            .find_iter(text)
            .map(|m| {
                let w = m.as_str().to_lowercase();
                self.en_dict
                    .analyze(&w)
                    .into_iter()
                    .next()
                    .map(|p| p.lemma.to_lowercase())
                    .unwrap_or(w)
            })
            .collect()
    }

    /// Lemma-aware EN glossary-term presence: `alien ships` matches `alien
    /// ship`, while `land` never matches inside `island`.
    pub fn en_term_present(&self, text: &str, term: &str) -> bool {
        let lemmas = self.en_lemmas(text);
        self.en_term_present_in_lemmas(&lemmas, term)
    }

    pub fn en_term_present_in_lemmas(&self, text_lemmas: &[String], term: &str) -> bool {
        self.en_term_present_in_tokens_and_lemmas(&[], text_lemmas, term)
    }

    /// Lemma-aware EN glossary matching that prevents participial terms such as
    /// `Shrouded` (`саванцы`) from falsely matching the base noun `Shroud`
    /// (`Саван`) when `enmorph` reduces both to `shroud`.
    pub fn en_term_present_in_tokens_and_lemmas(
        &self,
        text_tokens: &[String],
        text_lemmas: &[String],
        term: &str,
    ) -> bool {
        let term_raw: Vec<String> = WORD_TOKEN_RE
            .find_iter(term)
            .map(|m| m.as_str().to_lowercase())
            .collect();
        let term_tokens: Vec<String> = term_raw
            .iter()
            .map(|w| {
                self.en_dict
                    .analyze(w)
                    .into_iter()
                    .next()
                    .map(|p| p.lemma.to_lowercase())
                    .unwrap_or_else(|| w.clone())
            })
            .collect();
        if term_tokens.is_empty() || term_tokens.len() > text_lemmas.len() {
            return false;
        }
        let check_surface = text_tokens.len() == text_lemmas.len();
        text_lemmas
            .windows(term_tokens.len())
            .enumerate()
            .any(|(start, window)| {
                if window != term_tokens.as_slice() {
                    return false;
                }
                if !check_surface {
                    return true;
                }
                term_raw.iter().enumerate().all(|(offset, t_raw)| {
                    let s_raw = &text_tokens[start + offset];
                    let t_part =
                        t_raw.len() >= 5 && (t_raw.ends_with("ed") || t_raw.ends_with("ing"));
                    let s_part =
                        s_raw.len() >= 5 && (s_raw.ends_with("ed") || s_raw.ends_with("ing"));
                    t_part == s_part
                })
            })
    }

    /// Validates whether a candidate Russian phrase from `ULTIMATE_GLOSSARY.csv`
    /// actually agrees in gender/number/case/animacy:
    /// - adjective + noun (`новый актера`, `второй сутки`)
    /// - numeric ordinal + noun (`25-й заседание`, `5-й версия`, `500летний годовщина`)
    /// - uninflected `NOUN(nom) + NOUN(nom)` lemmatization stubs (`миллиард доллар`, `номер телефон`)
    pub fn ru_phrase_has_valid_agreement(&self, phrase: &str) -> bool {
        if let Some(caps) = ORDINAL_PAIR_RE.captures(phrase) {
            let suffix = caps[1].to_lowercase();
            let noun = caps[2].to_lowercase();
            let noun_parses: Vec<_> = self
                .ru_dict
                .analyze(&noun)
                .iter()
                .filter_map(|p| self.ru_dict.ud_tag(p.ud))
                .filter(|t| t.pos() == "NOUN")
                .collect();
            if noun_parses.is_empty() {
                return true;
            }
            let ok = noun_parses.iter().any(|n| {
                let number = n.feat("Number");
                let case = n.feat("Case");
                let gender = n.feat("Gender");
                match suffix.as_str() {
                    "й" | "ый" | "ий" | "летний" => {
                        let masc_nom = gender == Some("Masc")
                            && matches!(case, None | Some("Nom") | Some("Acc"));
                        let gen_form = matches!(case, Some("Gen"));
                        (masc_nom && number != Some("Plur")) || gen_form
                    }
                    "го" | "ого" | "его" | "летнего" => {
                        case == Some("Gen") && matches!(gender, Some("Masc" | "Neut"))
                    }
                    "му" | "ому" | "ему" => {
                        case == Some("Dat") && matches!(gender, Some("Masc" | "Neut"))
                    }
                    "м" | "ом" | "ем" => {
                        case == Some("Loc") && matches!(gender, Some("Masc" | "Neut"))
                    }
                    "ым" | "им" => {
                        case == Some("Ins") && matches!(gender, Some("Masc" | "Neut"))
                    }
                    "ая" | "яя" | "летняя" => {
                        gender == Some("Fem")
                            && number != Some("Plur")
                            && matches!(case, None | Some("Nom"))
                    }
                    "ой" | "ей" | "летней" => {
                        matches!(case, Some("Gen" | "Dat" | "Ins" | "Loc"))
                            && matches!(gender, Some("Fem") | None)
                    }
                    "ую" | "юю" => {
                        case == Some("Acc") && gender == Some("Fem") && number != Some("Plur")
                    }
                    "ое" | "ее" | "летнее" => {
                        gender == Some("Neut")
                            && number != Some("Plur")
                            && matches!(case, None | Some("Nom") | Some("Acc"))
                    }
                    "ые" | "ие" | "летние" => {
                        number == Some("Plur") && matches!(case, None | Some("Nom") | Some("Acc"))
                    }
                    "ых" | "их" | "летних" => {
                        number == Some("Plur") && matches!(case, Some("Gen" | "Loc"))
                    }
                    "ыми" | "ими" => number == Some("Plur") && case == Some("Ins"),
                    _ => true,
                }
            });
            return ok;
        }
        let words: Vec<&str> = WORD_TOKEN_RE
            .find_iter(phrase)
            .map(|m| m.as_str())
            .collect();
        if words.len() < 2 {
            return true;
        }
        let last_lower = words[words.len() - 1].to_lowercase();
        let last_parses = self.ru_dict.analyze(&last_lower);
        let last_nouns: Vec<_> = last_parses
            .iter()
            .filter_map(|p| self.ru_dict.ud_tag(p.ud))
            .filter(|t| t.pos() == "NOUN")
            .collect();
        if !last_nouns.is_empty() {
            for prev in words[..words.len() - 1].iter().rev().take(2) {
                let prev_lower = prev.to_lowercase();
                let prev_parses = self.ru_dict.analyze(&prev_lower);
                let adjs: Vec<_> = prev_parses
                    .iter()
                    .filter_map(|p| self.ru_dict.ud_tag(p.ud))
                    .filter(|t| {
                        matches!(t.pos(), "ADJ" | "DET")
                            && (t.feat("Number").is_some()
                                || t.feat("Case").is_some()
                                || t.feat("Gender").is_some())
                    })
                    .collect();
                if adjs.is_empty() {
                    continue;
                }
                let adj_f: Vec<_> = adjs
                    .iter()
                    .map(|t| {
                        (
                            t.feat("Number"),
                            t.feat("Case"),
                            t.feat("Gender"),
                            t.feat("Animacy"),
                        )
                    })
                    .collect();
                let noun_f: Vec<_> = last_nouns
                    .iter()
                    .map(|t| {
                        (
                            t.feat("Number"),
                            t.feat("Case"),
                            t.feat("Gender"),
                            t.feat("Animacy"),
                        )
                    })
                    .collect();
                if !adjectives_agree_with_nouns(&adj_f, &noun_f) {
                    return false;
                }
                return true;
            }
        }
        if words.len() != 2 || phrase.contains('-') {
            return true;
        }
        let w0_lower = words[0].to_lowercase();
        let a_parses = self.ru_dict.analyze(&w0_lower);
        let n_parses = last_parses;
        let adjs: Vec<_> = a_parses
            .iter()
            .filter_map(|p| self.ru_dict.ud_tag(p.ud))
            .filter(|t| {
                matches!(t.pos(), "ADJ" | "DET")
                    && (t.feat("Number").is_some()
                        || t.feat("Case").is_some()
                        || t.feat("Gender").is_some())
            })
            .collect();
        let nouns: Vec<_> = n_parses
            .iter()
            .filter_map(|p| self.ru_dict.ud_tag(p.ud))
            .filter(|t| t.pos() == "NOUN")
            .collect();
        if !adjs.is_empty() && !nouns.is_empty() {
            let adj_f: Vec<_> = adjs
                .iter()
                .map(|t| {
                    (
                        t.feat("Number"),
                        t.feat("Case"),
                        t.feat("Gender"),
                        t.feat("Animacy"),
                    )
                })
                .collect();
            let noun_f: Vec<_> = nouns
                .iter()
                .map(|t| {
                    (
                        t.feat("Number"),
                        t.feat("Case"),
                        t.feat("Gender"),
                        t.feat("Animacy"),
                    )
                })
                .collect();
            return adjectives_agree_with_nouns(&adj_f, &noun_f);
        }
        // Catch uninflected `NOUN(nom) + NOUN(nom)` lemmatization stubs like
        // `миллиард доллар`, `миллион доллар`, `номер телефон`, `сотня женщина`,
        // `часть вода`, `рост продажа`, `база данные`.
        let w1_starts_upper = words[1].chars().next().is_some_and(|c| c.is_uppercase());
        if !w1_starts_upper
            && adjs.is_empty()
            && !nouns.is_empty()
            && GENITIVE_HEAD_NOUNS.contains(&w0_lower.as_str())
        {
            let w0_is_nom = a_parses
                .iter()
                .filter_map(|p| self.ru_dict.ud_tag(p.ud))
                .any(|t| t.pos() == "NOUN" && t.feat("Case") == Some("Nom"));
            let w1_has_oblique = n_parses
                .iter()
                .filter_map(|p| self.ru_dict.ud_tag(p.ud))
                .any(|t| {
                    t.pos() == "NOUN"
                        && matches!(t.feat("Case"), Some("Gen" | "Dat" | "Ins" | "Loc"))
                });
            let w1_has_nom = nouns.iter().any(|t| t.feat("Case") == Some("Nom"));
            let w1_nom_primary = n_parses.iter().any(|p| {
                p.lemma.to_lowercase() == last_lower
                    && self
                        .ru_dict
                        .ud_tag(p.ud)
                        .is_some_and(|t| t.pos() == "NOUN" && t.feat("Case") == Some("Nom"))
            });
            if w0_is_nom && w1_has_nom && (w1_nom_primary || !w1_has_oblique) {
                return false;
            }
        }
        true
    }

    /// Port of our `RussianLinguisticAnalyzer` sentence rhythm metric (`foundation.py`).
    /// Target corridor: `CV = std / avg ∈ [0.45, 0.85]` scores `1.0`;
    /// `None` when `n < 4`; monotony flag for 3+ consecutive close lengths.
    pub fn sentence_rhythm_ru(&self, text: &str) -> RhythmStats {
        let sents = self.split_sentences_ru(text);
        let lengths: Vec<f64> = sents
            .iter()
            .map(|s| WORD_TOKEN_RE.find_iter(s).count() as f64)
            .filter(|&n| n > 0.0)
            .collect();
        if lengths.is_empty() {
            return RhythmStats {
                sentence_count: 0,
                avg_words: 0.0,
                std_words: 0.0,
                rhythm_score: None,
                monotonous_run: false,
            };
        }
        let avg = lengths.iter().sum::<f64>() / lengths.len() as f64;
        let var = lengths.iter().map(|x| (x - avg).powi(2)).sum::<f64>() / lengths.len() as f64;
        let std = var.sqrt();
        let rhythm_score = if lengths.len() < 4 {
            None
        } else {
            let cv = std / avg.max(1.0);
            Some(rhythm_score_from_cv(cv))
        };
        let monotonous_run = lengths.windows(3).any(|w| {
            let min = w.iter().copied().fold(f64::INFINITY, f64::min);
            let max = w.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            max - min <= 2.0
        });
        RhythmStats {
            sentence_count: lengths.len(),
            avg_words: avg,
            std_words: std,
            rhythm_score,
            monotonous_run,
        }
    }

    /// Fast Aho-Corasick + `rumorph` lemma-rescue glossary compliance check
    /// combining `BookCraft-LLM-rs` alias matching and our `new/app/quality/audit.py`.
    pub fn check_glossary_compliance(
        &self,
        src: &str,
        tgt: &str,
        entries: &[(String, String)],
    ) -> GlossaryCheckResult {
        if entries.is_empty() {
            return GlossaryCheckResult {
                expected: 0,
                matched: 0,
                missing: Vec::new(),
                rescued_by_lemma: Vec::new(),
            };
        }
        let en_keys: Vec<&str> = entries.iter().map(|(e, _)| e.as_str()).collect();
        let ac = match AhoCorasickBuilder::new()
            .ascii_case_insensitive(true)
            .match_kind(MatchKind::Standard)
            .build(&en_keys)
        {
            Ok(a) => a,
            Err(_) => {
                return GlossaryCheckResult {
                    expected: 0,
                    matched: 0,
                    missing: Vec::new(),
                    rescued_by_lemma: Vec::new(),
                };
            }
        };

        let mut expected_pairs: HashMap<usize, (&str, &str)> = HashMap::new();
        for m in ac.find_overlapping_iter(src) {
            let start = m.start();
            let end = m.end();
            let prev_alnum = src[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric());
            let next_alnum = src[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric());
            if prev_alnum || next_alnum {
                continue;
            }
            let idx = m.pattern().as_usize();
            expected_pairs.insert(idx, (&entries[idx].0, &entries[idx].1));
        }
        // N8-06: inflected EN variants (`alien ships` → term `alien ship`)
        // match by enmorph lemmas, with strict token boundaries (`land` never
        // matches `island`).
        if expected_pairs.len() < entries.len() {
            let src_tokens: Vec<String> = WORD_TOKEN_RE
                .find_iter(src)
                .map(|m| m.as_str().to_lowercase())
                .collect();
            let src_lemmas = self.en_lemmas(src);
            for (idx, (en, _)) in entries.iter().enumerate() {
                if !expected_pairs.contains_key(&idx)
                    && self.en_term_present_in_tokens_and_lemmas(&src_tokens, &src_lemmas, en)
                {
                    expected_pairs.insert(idx, (en, &entries[idx].1));
                }
            }
        }

        if expected_pairs.is_empty() {
            return GlossaryCheckResult {
                expected: 0,
                matched: 0,
                missing: Vec::new(),
                rescued_by_lemma: Vec::new(),
            };
        }

        let sentence_chunks: Vec<&str> = SENTENCE_SPLIT_RE
            .split(tgt)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let sentence_tokens: Vec<Vec<String>> = sentence_chunks
            .iter()
            .map(|s| {
                WORD_TOKEN_RE
                    .find_iter(s)
                    .map(|m| normalize_yo(&m.as_str().to_lowercase()))
                    .collect()
            })
            .collect();
        let sentence_lemmas: Vec<Vec<String>> = sentence_chunks
            .iter()
            .map(|s| self.ru_lemmas(s))
            .filter(|l| !l.is_empty())
            .collect();
        let mut matched = 0usize;
        let mut missing = Vec::new();
        let mut rescued = Vec::new();

        for (en, ru) in expected_pairs.values() {
            let ru_l = normalize_yo(&ru.trim().to_lowercase());
            if ru_l.is_empty() {
                continue;
            }
            let ru_tokens: Vec<String> = WORD_TOKEN_RE
                .find_iter(&ru_l)
                .map(|m| normalize_yo(&m.as_str().to_lowercase()))
                .collect();
            if !ru_tokens.is_empty()
                && sentence_tokens
                    .iter()
                    .any(|tokens| contains_token_phrase(tokens, &ru_tokens))
            {
                matched += 1;
                continue;
            }
            let req_lemmas = self.ru_lemmas(&ru_l);
            let stem_matched = ru_tokens.len() == 1
                && ru_tokens[0].chars().count() >= 5
                && !self.is_known_ru_word(&ru_tokens[0])
                && sentence_tokens.iter().any(|tokens| {
                    let stem = trim_ru_ending(&ru_tokens[0]);
                    stem.chars().count() >= 4 && tokens.iter().any(|t| t.starts_with(stem))
                });
            if sentence_lemmas
                .iter()
                .any(|lemmas| phrase_lemmas_present(&req_lemmas, lemmas, 2))
                || stem_matched
            {
                matched += 1;
                rescued.push(format!("{en} → {ru}"));
            } else {
                missing.push(format!("{en} → {ru}"));
            }
        }
        missing.sort();
        rescued.sort();
        GlossaryCheckResult {
            expected: expected_pairs.len(),
            matched,
            missing,
            rescued_by_lemma: rescued,
        }
    }
}

static SENTENCE_SPLIT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[.!?…\n]+").expect("valid regex"));

fn normalize_yo(s: &str) -> String {
    s.replace('ё', "е").replace('Ё', "Е")
}

/// Strip a single trailing Russian vowel/`й`/`ь` from an invented term so
/// `медрей` → `медре` matches inflected forms like `медрея`/`медрею`/`медрее`.
fn trim_ru_ending(word: &str) -> &str {
    word.strip_suffix(|c: char| {
        matches!(
            c,
            'а' | 'я' | 'о' | 'е' | 'ё' | 'и' | 'ы' | 'у' | 'ю' | 'й' | 'ь'
        )
    })
    .unwrap_or(word)
}

fn contains_token_phrase(haystack: &[String], needle: &[String]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

type FeatTuple<'a> = (
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
);

fn adjectives_agree_with_nouns(adjs: &[FeatTuple<'_>], nouns: &[FeatTuple<'_>]) -> bool {
    for a in adjs {
        for n in nouns {
            let (an, nn) = (a.0, n.0);
            let (ac, nc) = (a.1, n.1);
            let (ag, ng) = (a.2, n.2);
            let (aa, na) = (a.3, n.3);
            let num_ok = an.is_none() || nn.is_none() || an == nn;
            let case_ok = ac.is_none() || nc.is_none() || ac == nc;
            let is_plur = nn == Some("Plur");
            let gen_ok = is_plur || ag.is_none() || ng.is_none() || ag == ng;
            let anim_ok = ac != Some("Acc") || aa.is_none() || na.is_none() || aa == na;
            if num_ok && case_ok && gen_ok && anim_ok {
                return true;
            }
        }
    }
    false
}

fn rhythm_score_from_cv(cv: f64) -> f64 {
    if !cv.is_finite() {
        return 0.0;
    }
    if (0.45..=0.85).contains(&cv) {
        1.0
    } else if cv < 0.45 {
        (cv / 0.45).clamp(0.0, 1.0)
    } else if cv <= 1.20 {
        1.0 - 0.5 * ((cv - 0.85) / (1.20 - 0.85))
    } else {
        (0.5 - 0.5 * ((cv - 1.20) / 1.0)).max(0.0)
    }
}

/// Order-free lemma presence within a strict sliding window of
/// `req.len() + max_gap` tokens inside one sentence (`LIT-16`/`F44`).
fn phrase_lemmas_present(req: &[String], tgt: &[String], max_gap: usize) -> bool {
    if req.is_empty() {
        return false;
    }
    let window = req.len() + max_gap;
    if window == 0 || tgt.len() < req.len() {
        return false;
    }
    for start in 0..tgt.len() {
        let end = (start + window).min(tgt.len());
        let slice = &tgt[start..end];
        if req.iter().all(|need| slice.iter().any(|t| t == need)) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn morph() -> MorphEngine {
        MorphEngine::bundled().expect("bundled NLP")
    }

    fn rhythm_from_lengths(m: &MorphEngine, lengths: &[usize]) -> RhythmStats {
        let text = lengths
            .iter()
            .map(|&n| vec!["слово"; n].join(" ") + ".")
            .collect::<Vec<_>>()
            .join(" ");
        m.sentence_rhythm_ru(&text)
    }

    #[test]
    fn lit10_f45_sentence_rhythm_contract() {
        let m = morph();
        for n in 0..=3usize {
            let st = rhythm_from_lengths(&m, &vec![8; n]);
            assert_eq!(st.sentence_count, n);
            assert!(st.rhythm_score.is_none(), "n={n} must be None");
        }
        let metronome = rhythm_from_lengths(&m, &[12, 12, 12, 12, 12]);
        let live = rhythm_from_lengths(&m, &[3, 24, 5, 19, 2]);
        let corridor = rhythm_from_lengths(&m, &[4, 16, 6, 14, 10]);
        assert!(metronome.monotonous_run);
        assert!(!live.monotonous_run);
        let metronome_score = metronome.rhythm_score.expect("n=5 score");
        let live_score = live.rhythm_score.expect("n=5 score");
        assert!(
            live_score > metronome_score,
            "{live_score} > {metronome_score}"
        );
        assert_eq!(corridor.rhythm_score, Some(1.0));
        assert!(metronome_score < 0.05);
    }

    #[test]
    fn f13_f40_f43_agreement_and_ordinal_contract() {
        let m = morph();
        assert!(!m.ru_phrase_has_valid_agreement("сотня женщина"));
        assert!(!m.ru_phrase_has_valid_agreement("самый первый женщина"));
        assert!(!m.ru_phrase_has_valid_agreement("часть вода"));
        assert!(!m.ru_phrase_has_valid_agreement("рост продажа"));
        assert!(!m.ru_phrase_has_valid_agreement("база данные"));
        assert!(m.ru_phrase_has_valid_agreement("5-ой главы"));
        assert!(m.ru_phrase_has_valid_agreement("25-м заседании"));
        assert!(m.ru_phrase_has_valid_agreement("5-й главы"));
        assert!(!m.ru_phrase_has_valid_agreement("25-й заседание"));
    }

    #[test]
    fn lit16_f43_f44_glossary_boundaries_yo_and_overlap() {
        let m = morph();
        let gl = vec![("peace".to_string(), "мир".to_string())];
        let bad = m.check_glossary_compliance("Peace be with you.", "Мирный вечер.", &gl);
        assert_eq!(bad.expected, 1);
        assert_eq!(bad.matched, 0, "мирный must not satisfy мир");
        let ok = m.check_glossary_compliance("Peace be with you.", "Он ушёл с миром.", &gl);
        assert_eq!(ok.matched, 1);

        let yo = vec![("black".to_string(), "чёрный".to_string())];
        let yo_rep = m.check_glossary_compliance("Black clay.", "Черная глина.", &yo);
        assert_eq!(yo_rep.matched, 1, "ё/е must match for comparison");

        let clay = vec![("alien clay".to_string(), "чужая глина".to_string())];
        let inv = m.check_glossary_compliance(
            "Alien clay was everywhere.",
            "Глина, чужая и липкая, лежала всюду.",
            &clay,
        );
        assert_eq!(inv.matched, 1, "free word order must be accepted: {inv:?}");

        let overlap = vec![
            ("alien".to_string(), "чужой".to_string()),
            ("alien clay".to_string(), "чужая глина".to_string()),
        ];
        let rep = m.check_glossary_compliance(
            "He stepped onto the alien clay.",
            "Он ступил на чужую глину.",
            &overlap,
        );
        assert_eq!(rep.expected, 2);
        assert_eq!(rep.matched, 2);

        let far = m.check_glossary_compliance("Alien clay.", "Чужая.\n\nГлина.", &clay);
        assert_eq!(far.matched, 0, "paragraph split must not rescue phrase");
    }

    #[test]
    fn live_pilot_medrey_inflected_glossary_and_spell_allowlist() {
        let m = morph();
        let gl = vec![("medrey".to_string(), "медрей".to_string())];
        let rep = m.check_glossary_compliance(
            "They walked to the edge of the medrey.",
            "Они отправились на край владений медрея.",
            &gl,
        );
        assert_eq!(rep.expected, 1);
        assert_eq!(rep.matched, 1, "expected stem rescue for медрея: {rep:?}");
        assert!(rep.missing.is_empty(), "{rep:?}");

        let allowed = HashSet::from(["медрей".to_string()]);
        let unknown = m.unknown_russian_words("на краю владений медрея", &allowed);
        assert!(
            unknown.is_empty(),
            "медрея should match allowlisted медрей: {unknown:?}"
        );

        // Shroud regression: participial `Shrouded` must NOT match base noun `Shroud`.
        let shroud_gl = vec![
            ("Shroud".to_string(), "Саван".to_string()),
            ("Shrouded".to_string(), "саванцы".to_string()),
        ];
        let shroud_only = m.check_glossary_compliance(
            "Shroud crushed the drone.",
            "Саван раздавил дрон.",
            &shroud_gl,
        );
        assert_eq!(shroud_only.expected, 1, "{shroud_only:?}");
        assert_eq!(shroud_only.matched, 1, "{shroud_only:?}");
        assert!(shroud_only.missing.is_empty(), "{shroud_only:?}");

        let shrouded_real = m.check_glossary_compliance(
            "The Shrouded watched us.",
            "Саванцы наблюдали за нами.",
            &shroud_gl,
        );
        assert_eq!(shrouded_real.expected, 1, "{shrouded_real:?}");
        assert_eq!(shrouded_real.matched, 1, "{shrouded_real:?}");
    }
}
