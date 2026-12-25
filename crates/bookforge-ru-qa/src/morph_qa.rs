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

static CYR_WORD_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?u)[\p{Cyrillic}]+").expect("valid regex"));
static WORD_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?u)[^\W\d_]+").expect("valid regex"));
static ORDINAL_PAIR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?iu)^\s*\d+-?(й|ый|ий|ой|ая|яя|ое|ее|ые|ие|летний|летняя|летнее|летние)\s+([а-яё]+)\s*$",
    )
    .expect("valid regex")
});
const GENITIVE_HEAD_NOUNS: &[&str] = &[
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
    pub rhythm_score: f64,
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
            if allowed.contains(w) || seen.contains(w) {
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

    pub fn ru_lemmas(&self, text: &str) -> Vec<String> {
        WORD_TOKEN_RE
            .find_iter(text)
            .map(|m| {
                let w = m.as_str().to_lowercase();
                self.ru_dict
                    .analyze(&w)
                    .into_iter()
                    .next()
                    .map(|p| p.lemma.to_lowercase())
                    .unwrap_or(w)
            })
            .collect()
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
            let expected_gender = match suffix.as_str() {
                "й" | "ый" | "ий" | "ой" | "летний" => Some("Masc"),
                "ая" | "яя" | "летняя" => Some("Fem"),
                "ое" | "ее" | "летнее" => Some("Neut"),
                _ => None,
            };
            let is_plur_suffix = matches!(suffix.as_str(), "ые" | "ие" | "летние");
            let parses = self.ru_dict.analyze(&noun);
            let nouns: Vec<_> = parses
                .iter()
                .filter_map(|p| self.ru_dict.ud_tag(p.ud))
                .filter(|t| t.pos() == "NOUN")
                .collect();
            if !nouns.is_empty() {
                if is_plur_suffix {
                    if !nouns.iter().any(|n| n.feat("Number") == Some("Plur")) {
                        return false;
                    }
                } else if let Some(eg) = expected_gender {
                    let ok = nouns.iter().any(|n| {
                        let ng = n.feat("Gender");
                        n.feat("Number") != Some("Plur")
                            && (ng.is_none() || ng == Some(eg))
                            && matches!(n.feat("Case"), None | Some("Nom") | Some("Acc"))
                    });
                    if !ok {
                        return false;
                    }
                }
            }
            return true;
        }
        let words: Vec<&str> = WORD_TOKEN_RE
            .find_iter(phrase)
            .map(|m| m.as_str())
            .collect();
        if words.len() != 2 || phrase.contains('-') {
            return true;
        }
        let w0_lower = words[0].to_lowercase();
        let w1_lower = words[1].to_lowercase();
        let a_parses = self.ru_dict.analyze(&w0_lower);
        let n_parses = self.ru_dict.analyze(&w1_lower);
        let adjs: Vec<_> = a_parses
            .iter()
            .filter_map(|p| self.ru_dict.ud_tag(p.ud))
            .filter(|t| matches!(t.pos(), "ADJ" | "DET"))
            .collect();
        let nouns: Vec<_> = n_parses
            .iter()
            .filter_map(|p| self.ru_dict.ud_tag(p.ud))
            .filter(|t| t.pos() == "NOUN")
            .collect();
        if !adjs.is_empty() && !nouns.is_empty() {
            let mut adj_noun_ok = false;
            for a in &adjs {
                for n in &nouns {
                    let (an, nn) = (a.feat("Number"), n.feat("Number"));
                    let (ac, nc) = (a.feat("Case"), n.feat("Case"));
                    let (ag, ng) = (a.feat("Gender"), n.feat("Gender"));
                    let (aa, na) = (a.feat("Animacy"), n.feat("Animacy"));
                    let num_ok = an.is_none() || nn.is_none() || an == nn;
                    let case_ok = ac.is_none() || nc.is_none() || ac == nc;
                    let is_plur = nn == Some("Plur");
                    let gen_ok = is_plur || ag.is_none() || ng.is_none() || ag == ng;
                    let anim_ok = ac != Some("Acc") || aa.is_none() || na.is_none() || aa == na;
                    if num_ok && case_ok && gen_ok && anim_ok {
                        adj_noun_ok = true;
                        break;
                    }
                }
                if adj_noun_ok {
                    break;
                }
            }
            return adj_noun_ok;
        }
        // Catch uninflected `NOUN(nom) + NOUN(nom)` lemmatization stubs like
        // `миллиард доллар`, `миллион доллар`, `номер телефон`.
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
            let w1_has_nom_sg = nouns
                .iter()
                .any(|t| t.feat("Case") == Some("Nom") && t.feat("Number") == Some("Sing"));
            if w0_is_nom && w1_has_nom_sg && !w1_has_oblique {
                return false;
            }
        }
        true
    }

    /// Port of our `RussianLinguisticAnalyzer` sentence rhythm metric (`foundation.py`).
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
                rhythm_score: 0.0,
            };
        }
        let avg = lengths.iter().sum::<f64>() / lengths.len() as f64;
        let var = lengths.iter().map(|x| (x - avg).powi(2)).sum::<f64>() / lengths.len() as f64;
        let std = var.sqrt();
        let rhythm_score = (1.0 - (std / avg.max(1.0)).min(1.0)).max(0.0);
        RhythmStats {
            sentence_count: lengths.len(),
            avg_words: avg,
            std_words: std,
            rhythm_score,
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
            .match_kind(MatchKind::LeftmostLongest)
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
        for m in ac.find_iter(src) {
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

        if expected_pairs.is_empty() {
            return GlossaryCheckResult {
                expected: 0,
                matched: 0,
                missing: Vec::new(),
                rescued_by_lemma: Vec::new(),
            };
        }

        let tgt_lower = tgt.to_lowercase();
        let tgt_lemmas = self.ru_lemmas(tgt);
        let mut matched = 0usize;
        let mut missing = Vec::new();
        let mut rescued = Vec::new();

        for (en, ru) in expected_pairs.values() {
            let ru_l = ru.trim().to_lowercase();
            if ru_l.is_empty() {
                continue;
            }
            if tgt_lower.contains(&ru_l) {
                matched += 1;
                continue;
            }
            let req_lemmas = self.ru_lemmas(&ru_l);
            if phrase_lemmas_present(&req_lemmas, &tgt_lemmas, 2) {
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

fn phrase_lemmas_present(req: &[String], tgt: &[String], max_gap: usize) -> bool {
    if req.is_empty() {
        return false;
    }
    let mut start = 0usize;
    while let Some(pos) = tgt[start..].iter().position(|t| t == &req[0]) {
        let mut cur = start + pos;
        let mut ok = true;
        for need in &req[1..] {
            let hi = (cur + 1 + max_gap + 1).min(tgt.len());
            if cur + 1 >= hi {
                ok = false;
                break;
            }
            if let Some(next_off) = tgt[cur + 1..hi].iter().position(|t| t == need) {
                cur = cur + 1 + next_off;
            } else {
                ok = false;
                break;
            }
        }
        if ok {
            return true;
        }
        start = start + pos + 1;
        if start >= tgt.len() {
            break;
        }
    }
    false
}
