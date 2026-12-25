//! Book-level deterministic term, name, casing, and forbidden-variant drift
//! detection (`Shroud v2` full-book audit §3.A.5).

use crate::{MqmDimension, RuQaFinding, Severity};
use bookforge_core::style::ForbiddenVariant;
use regex::Regex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

static CAP_CYR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?u)\b[А-ЯЁ][а-яё]{3,}\b").expect("valid regex"));
static ID_TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?u)\b([А-ЯЁ][а-яё]{3,})[\s\-]?(\d+[a-zA-Z]?)\b").expect("valid regex")
});

/// Check a single translated block against explicit `forbidden_variants` from the Book Bible.
pub fn check_forbidden_variants(target: &str, forbidden: &[ForbiddenVariant]) -> Vec<RuQaFinding> {
    if target.trim().is_empty() || forbidden.is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    let lower = target.to_lowercase();
    for rule in forbidden {
        for bad in &rule.banned_ru {
            let b = bad.trim();
            if b.is_empty() {
                continue;
            }
            let b_low = b.to_lowercase();
            let hit = find_word_boundary(&lower, &b_low);
            if hit {
                findings.push(RuQaFinding {
                    code: "GLOSSARY-FORBIDDEN".into(),
                    dimension: MqmDimension::Terminology,
                    severity: Severity::Error,
                    message: format!(
                        "Forbidden translation '{b}' used for '{}' (canonical: '{}')",
                        rule.source, rule.canonical
                    ),
                    snippet: b.to_string(),
                });
            }
        }
    }
    findings
}

fn find_word_boundary(haystack_lower: &str, needle_lower: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack_lower[start..].find(needle_lower) {
        let abs = start + pos;
        let end = abs + needle_lower.len();
        let before_ok = haystack_lower[..abs]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after_ok = haystack_lower[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        start = abs + needle_lower.chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Book-level report of likely spelling/transliteration/casing/ID-format drifts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookDriftReport {
    pub block_index: usize,
    pub finding: RuQaFinding,
}

/// Detect across an entire book:
/// 1. Proper-name clusters within Levenshtein distance <= 2 (e.g. `Скин`/`Скиен`/`Скьен`, `Умбар`/`Уммар`).
/// 2. Glossary term casing drift (e.g. `Пеленчатые` vs `пеленчатые`).
/// 3. Numeric-ID format drift (e.g. `Старатель413`, `Старатель 413`, `Старатель-413`).
pub fn check_book_term_drift(
    blocks: &[&str],
    glossary_canon: &[(String, String)],
) -> Vec<BookDriftReport> {
    let mut reports = Vec::new();
    let mut name_counts: HashMap<String, (usize, usize)> = HashMap::new(); // form -> (count, first_block)
    let mut id_formats: HashMap<String, BTreeMap<String, (usize, usize)>> = HashMap::new(); // key -> variant -> (count, first_block)

    for (block_index, text) in blocks.iter().enumerate() {
        for m in CAP_CYR_RE.find_iter(text) {
            let w = m.as_str();
            let before = text[..m.start()].trim_end();
            // Skip sentence starts to avoid gathering common capitalized words.
            let is_sentence_start = before.is_empty()
                || before
                    .chars()
                    .next_back()
                    .is_some_and(|c| matches!(c, '.' | '!' | '?' | '…' | '\n' | '—' | '–' | '«'));
            if is_sentence_start {
                continue;
            }
            name_counts
                .entry(w.to_string())
                .and_modify(|e| e.0 += 1)
                .or_insert((1, block_index));
        }

        for cap in ID_TOKEN_RE.captures_iter(text) {
            let stem = cap.get(1).map_or("", |m| m.as_str());
            let digits = cap.get(2).map_or("", |m| m.as_str());
            let full = cap.get(0).map_or("", |m| m.as_str());
            let key = format!("{}|{}", stem.to_lowercase(), digits.to_lowercase());
            id_formats
                .entry(key)
                .or_default()
                .entry(full.to_string())
                .and_modify(|e| e.0 += 1)
                .or_insert((1, block_index));
        }
    }

    // 1. Name transliteration drift (dominant >= 5 vs minority <= 4, distance 1..=2, same first letter).
    let mut candidates: Vec<(String, usize, usize)> = name_counts
        .into_iter()
        .filter(|(w, (cnt, _))| *cnt >= 1 && w.chars().count() >= 4)
        .map(|(w, (cnt, idx))| (w, cnt, idx))
        .collect();
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut reported_minority: HashSet<String> = HashSet::new();
    for (dom, dom_cnt, _) in candidates.iter().filter(|(_, c, _)| *c >= 5) {
        let dom_low = dom.to_lowercase();
        let dom_first = dom_low.chars().next();
        for (other, other_cnt, other_idx) in &candidates {
            if *other_cnt >= *dom_cnt || *other_cnt > 4 || reported_minority.contains(other) {
                continue;
            }
            let other_low = other.to_lowercase();
            if other_low == dom_low || other_low.chars().next() != dom_first {
                continue;
            }
            if dom_low.chars().count().abs_diff(other_low.chars().count()) > 2 {
                continue;
            }
            let dist = levenshtein(&dom_low, &other_low);
            if (1..=2).contains(&dist)
                && !same_ru_case_inflection(&dom_low, &other_low)
                && reported_minority.insert(other.clone())
            {
                reports.push(BookDriftReport {
                    block_index: *other_idx,
                    finding: RuQaFinding {
                        code: "TERM-NAME-DRIFT".into(),
                        dimension: MqmDimension::Terminology,
                        severity: Severity::Warning,
                        message: format!(
                            "Rare name spelling '{other}' ({other_cnt}x) near dominant '{dom}' ({dom_cnt}x)"
                        ),
                        snippet: other.clone(),
                    },
                });
            }
        }
    }

    // 2. Numeric ID format drift (`Старатель413b` vs `Старатель-413b` vs `Старатель 413b`).
    for variants in id_formats.values() {
        if variants.len() < 2 {
            continue;
        }
        let Some((dom, (dom_cnt, _))) = variants.iter().max_by_key(|(_, (c, _))| *c) else {
            continue;
        };
        for (var, (cnt, idx)) in variants {
            if var == dom {
                continue;
            }
            reports.push(BookDriftReport {
                block_index: *idx,
                finding: RuQaFinding {
                    code: "TERM-ID-FORMAT".into(),
                    dimension: MqmDimension::Terminology,
                    severity: Severity::Warning,
                    message: format!(
                        "Inconsistent ID format '{var}' ({cnt}x) vs dominant '{dom}' ({dom_cnt}x)"
                    ),
                    snippet: var.clone(),
                },
            });
        }
    }

    // 3. Glossary casing drift (mid-sentence Upper vs lower for single-word canon >= 5 chars).
    for (_, ru_canon) in glossary_canon {
        let word = ru_canon.trim();
        if word.contains(char::is_whitespace) || word.chars().count() < 5 {
            continue;
        }
        let low = word.to_lowercase();
        let mut upper_hits = 0usize;
        let mut lower_hits = 0usize;
        let mut first_minority: Option<(usize, &str)> = None;
        for (idx, text) in blocks.iter().enumerate() {
            let mut start = 0;
            let text_low = text.to_lowercase();
            while let Some(pos) = text_low[start..].find(&low) {
                let abs = start + pos;
                let end = abs + low.len();
                let before_ok = text_low[..abs]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric());
                let after_ok = text_low[end..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_alphanumeric());
                if before_ok && after_ok {
                    let before = text[..abs].trim_end();
                    let is_start = before.is_empty()
                        || before
                            .chars()
                            .next_back()
                            .is_some_and(|c| matches!(c, '.' | '!' | '?' | '…' | '\n' | '—' | '–'));
                    if !is_start {
                        let actual = &text[abs..end];
                        if actual.chars().next().is_some_and(char::is_uppercase) {
                            upper_hits += 1;
                            if first_minority.is_none() && lower_hits > upper_hits {
                                first_minority = Some((idx, actual));
                            }
                        } else {
                            lower_hits += 1;
                            if first_minority.is_none() && upper_hits > lower_hits {
                                first_minority = Some((idx, actual));
                            }
                        }
                    }
                }
                start = abs + low.chars().next().map_or(1, char::len_utf8);
            }
        }
        if upper_hits >= 3 && lower_hits >= 3 {
            let (idx, sample) = first_minority.unwrap_or((0, word));
            reports.push(BookDriftReport {
                block_index: idx,
                finding: RuQaFinding {
                    code: "TERM-CASE-DRIFT".into(),
                    dimension: MqmDimension::Terminology,
                    severity: Severity::Warning,
                    message: format!(
                        "Inconsistent casing for glossary term '{word}': upper={upper_hits}x vs lower={lower_hits}x"
                    ),
                    snippet: sample.to_string(),
                },
            });
        }
    }

    reports
}

/// Skip trivial Russian singular/plural case endings sharing the exact same stem
/// (`Умбар`/`Умбара`, `Пелена`/`Пелены`) so only true transliteration typos fire.
fn same_ru_case_inflection(a: &str, b: &str) -> bool {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let shared = a_chars
        .iter()
        .zip(b_chars.iter())
        .take_while(|(x, y)| x == y)
        .count();
    let min_len = a_chars.len().min(b_chars.len());
    shared >= 4 && shared + 1 >= min_len
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forbidden_variants_catch_shroud_and_shrouded_drifts() {
        let rules = vec![ForbiddenVariant {
            source: "Shroud".into(),
            canonical: "Пелена".into(),
            casing: None,
            banned_ru: vec!["Шрауд".into(), "Шрауда".into(), "шраудцы".into()],
        }];
        let hits = check_forbidden_variants("Там были Шрауда и шраудцы.", &rules);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].code, "GLOSSARY-FORBIDDEN");
    }

    #[test]
    fn book_term_drift_catches_name_typo_id_format_and_casing() {
        let blocks = vec![
            "Потом Скин сказал им.",
            "Потом Скин ответил.",
            "Потом Скин кивнул.",
            "Потом Скин пошёл.",
            "Потом Скин стоял.",
            "Потом Скьен вернулся.",
            "Вдали Старатель-413b летел.",
            "Снова Старатель413b мигнул.",
            "Встретили пеленчатые гостей.",
            "Встретили пеленчатые гостей.",
            "Встретили пеленчатые гостей.",
            "Встретили Пеленчатые гостей.",
            "Встретили Пеленчатые гостей.",
            "Встретили Пеленчатые гостей.",
        ];
        let glossary = vec![("Shrouded".to_string(), "пеленчатые".to_string())];
        let drift = check_book_term_drift(&blocks, &glossary);
        let codes: Vec<&str> = drift.iter().map(|r| r.finding.code.as_str()).collect();
        assert!(codes.contains(&"TERM-NAME-DRIFT"), "codes={codes:?}");
        assert!(codes.contains(&"TERM-ID-FORMAT"), "codes={codes:?}");
        assert!(codes.contains(&"TERM-CASE-DRIFT"), "codes={codes:?}");
    }
}
