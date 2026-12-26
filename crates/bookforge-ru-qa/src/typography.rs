//! Safe Russian post-processing & typography checks ported from
//! `d:\translator\new` (`_postprocess_russian_text`) and `Crabbb/book-translate`.

use crate::{MqmDimension, RuQaFinding, Severity};
use regex::Regex;
use std::sync::LazyLock;

static DIALOGUE_HYPHEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^([ \t]*)-([A-ZА-ЯЁ«"„]|[A-Za-zА-Яа-яЁё]{2})"#).expect("valid regex")
});
static CALQUE_MAN_WHO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"был\s+человеком\s*,?\s+который").expect("valid regex"));
static CALQUE_BECAME_MAN_WHO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"стал\s+человеком\s*,?\s+который").expect("valid regex"));
static SPACE_BEFORE_PUNCT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[ \t]+([,.!?;:])").expect("valid regex"));
static EXTRA_NEWLINES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\n{3,}").expect("valid regex"));
static COLLAPSE_WS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("valid regex"));
static INVISIBLE_UNICODE: LazyLock<Regex> = LazyLock::new(|| {
    // Combining acute/grave accents (`\u{0300}`/`\u{0301}`) are intentionally
    // preserved: they carry lexical stress (`за́мок` vs `замо́к`).
    Regex::new(r"[\u{200b}\u{200c}\u{200d}\u{feff}\u{2060}\u{200e}\u{200f}]")
        .expect("valid regex")
});
static BEZS_PREFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?iu)\b(без)([пфктшсчщц][а-яё]{3,})\b").expect("valid regex"));
static DANGLING_GERMAN_QUOTES_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"„([^“]+)“").expect("valid regex"));
static INLINE_DIALOGUE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[.!?»][ \t]+—[ \t]+[А-ЯЁ]").expect("valid regex"));
static STRAIGHT_QUOTE_CYR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""[0-9А-Яа-яЁё]|[0-9А-Яа-яЁё]""#).expect("valid regex"));
static ASCII_ELLIPSIS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\.\.\.").expect("valid regex"));
static HYPHEN_DASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\S (?:--?|–) \S").expect("valid regex"));
static GLUED_EMDASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[А-Яа-яЁё]—[А-Яа-яЁё]").expect("valid regex"));
static SPACE_EMDASH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" — ").expect("valid regex"));
static PREPOSITION_SPACE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)(^|[\s(«„])([вксоуВКСОУ]) ([А-Яа-яЁёA-Za-z0-9])").expect("valid regex")
});
static DIALOGUE_IN_QUOTES_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)«[^»]*„[^“]+“[^»]*»").expect("valid regex"));
static CYR_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?u)[А-Яа-яЁё]+").expect("valid regex"));

pub(crate) const SPEECH_ATTRIBUTION_VERBS: &[&str] = &[
    "сказал",
    "сказала",
    "сказали",
    "спросил",
    "спросила",
    "ответил",
    "ответила",
    "произнёс",
    "произнес",
    "произнесла",
    "проговорил",
    "проговорила",
    "прошептал",
    "прошептала",
    "крикнул",
    "крикнула",
    "бросил",
    "бросила",
    "добавил",
    "добавила",
    "заметил",
    "заметила",
    "возразил",
    "возразила",
    "продолжил",
    "продолжила",
    "повторил",
    "повторила",
    "усмехнулся",
    "усмехнулась",
    "улыбнулся",
    "улыбнулась",
    "кивнул",
    "кивнула",
    "вздохнул",
    "вздохнула",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YoPolicy {
    Keep,
    Force,
    Strip,
}

impl YoPolicy {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_lowercase().as_str() {
            "force" | "always" | "on" => Self::Force,
            "strip" | "remove" | "off" | "none" => Self::Strip,
            _ => Self::Keep,
        }
    }
}

const YO_WORDS: &[(&str, &str)] = &[
    ("еще", "ещё"),
    ("все", "всё"),
    ("ее", "её"),
    ("шел", "шёл"),
    ("пошел", "пошёл"),
    ("пришел", "пришёл"),
    ("ушел", "ушёл"),
    ("зашел", "зашёл"),
    ("нашел", "нашёл"),
    ("перевел", "перевёл"),
    ("привел", "привёл"),
    ("вел", "вёл"),
    ("нес", "нёс"),
    ("елка", "ёлка"),
    ("ел", "ёл"),
    ("желтый", "жёлтый"),
    ("черный", "чёрный"),
    ("темный", "тёмный"),
    ("легкий", "лёгкий"),
    ("теплый", "тёплый"),
    ("мертвый", "мёртвый"),
    ("ребенок", "ребёнок"),
    ("ученый", "учёный"),
    ("звезды", "звёзды"),
    ("слезы", "слёзы"),
];

fn apply_yo_policy(text: &str, policy: YoPolicy) -> String {
    match policy {
        YoPolicy::Keep => text.to_string(),
        YoPolicy::Strip => text.replace('ё', "е").replace('Ё', "Е"),
        YoPolicy::Force => {
            let mut out = text.to_string();
            for (plain, yo) in YO_WORDS {
                let re = Regex::new(&format!(r"(?iu)\b{}\b", regex::escape(plain)))
                    .expect("valid yo word regex");
                out = re
                    .replace_all(&out, |caps: &regex::Captures<'_>| {
                        let m = caps.get(0).expect("match 0").as_str();
                        if m.chars().next().is_some_and(char::is_uppercase) {
                            let mut chars = yo.chars();
                            match chars.next() {
                                Some(first) => {
                                    first.to_uppercase().collect::<String>() + chars.as_str()
                                }
                                None => yo.to_string(),
                            }
                        } else {
                            yo.to_string()
                        }
                    })
                    .into_owned();
            }
            out
        }
    }
}

fn normalize_quotes(text: &str) -> String {
    if !text.contains('"') {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut depth = 0usize;
    let mut in_guillemet = 0usize;
    let mut inner_open = false;
    for (i, &c) in chars.iter().enumerate() {
        if c == '«' {
            in_guillemet += 1;
            out.push(c);
            continue;
        }
        if c == '»' {
            in_guillemet = in_guillemet.saturating_sub(1);
            inner_open = false;
            out.push(c);
            continue;
        }
        if c != '"' {
            out.push(c);
            continue;
        }
        if in_guillemet > 0 {
            if !inner_open {
                out.push('„');
                inner_open = true;
            } else {
                out.push('“');
                inner_open = false;
            }
            continue;
        }
        let next_alnum = chars.get(i + 1).is_some_and(|ch| ch.is_alphanumeric());
        let prev_sep = i == 0
            || chars
                .get(i - 1)
                .is_some_and(|ch| ch.is_whitespace() || "([{—–:;,.".contains(*ch));
        if depth == 0 {
            out.push('«');
            depth = 1;
        } else if depth == 1 {
            if next_alnum && prev_sep {
                out.push('„');
                depth = 2;
            } else {
                out.push('»');
                depth = 0;
            }
        } else {
            out.push('“');
            depth -= 1;
        }
    }
    if depth == 1 {
        // Unbalanced: close the outer quote.
        out.push('»');
    } else if depth >= 2 {
        out.push('“');
        out.push('»');
    }
    out
}

/// Safe, non-destructive Russian typography & artifact cleanup.
/// Preserves contrastive possessives (`свою работу, а не мою`), dialogue
/// replies (`— Да.`), intentional refrains, and negative numbers (`-5`).
/// Deterministically repair 1-2 stray Latin homoglyphs embedded inside a
/// Cyrillic word (`Тиморaй` → `Тиморай`). Leaves real mixed words with
/// non-homoglyph Latin letters (`dошёл`) and pure Latin tokens (`NASA`) intact.
fn fix_cyrillic_homoglyphs(text: &str) -> String {
    fn to_cyr(c: char) -> Option<char> {
        match c {
            'a' => Some('а'),
            'c' => Some('с'),
            'e' => Some('е'),
            'o' => Some('о'),
            'p' => Some('р'),
            'x' => Some('х'),
            'y' => Some('у'),
            'A' => Some('А'),
            'B' => Some('В'),
            'C' => Some('С'),
            'E' => Some('Е'),
            'H' => Some('Н'),
            'K' => Some('К'),
            'M' => Some('М'),
            'O' => Some('О'),
            'P' => Some('Р'),
            'T' => Some('Т'),
            'X' => Some('Х'),
            _ => None,
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |w: &mut String, out: &mut String| {
        if w.is_empty() {
            return;
        }
        let mut cyr = 0usize;
        let mut lat = 0usize;
        let mut all_homoglyphs = true;
        for ch in w.chars() {
            if ('\u{0400}'..='\u{04FF}').contains(&ch) {
                cyr += 1;
            } else if ch.is_ascii_alphabetic() {
                lat += 1;
                if to_cyr(ch).is_none() {
                    all_homoglyphs = false;
                }
            }
        }
        if cyr >= 2 && (1..=2).contains(&lat) && all_homoglyphs {
            for ch in w.chars() {
                out.push(to_cyr(ch).unwrap_or(ch));
            }
        } else {
            out.push_str(w);
        }
        w.clear();
    };
    for ch in text.chars() {
        if ch.is_alphabetic() {
            word.push(ch);
        } else {
            flush(&mut word, &mut out);
            out.push(ch);
        }
    }
    flush(&mut word, &mut out);
    out
}

pub fn postprocess_russian_text(text: &str) -> String {
    postprocess_russian_text_with_yo(text, YoPolicy::Keep)
}

pub fn postprocess_russian_text_with_yo(text: &str, yo_policy: YoPolicy) -> String {
    if text.is_empty() {
        return String::new();
    }

    let kept_lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().starts_with("[СБОЙ:"))
        .collect();
    let mut out = kept_lines.join("\n");

    out = INVISIBLE_UNICODE.replace_all(&out, "").into_owned();
    out = fix_cyrillic_homoglyphs(&out);
    out = BEZS_PREFIX_RE
        .replace_all(&out, |caps: &regex::Captures<'_>| {
            let prefix = &caps[1];
            let rest = &caps[2];
            let fixed = if prefix.chars().next().is_some_and(char::is_uppercase) {
                "Бес"
            } else {
                "бес"
            };
            format!("{fixed}{rest}")
        })
        .into_owned();
    out = DIALOGUE_HYPHEN.replace_all(&out, "$1— $2").into_owned();
    out = SPACE_BEFORE_PUNCT.replace_all(&out, "$1").into_owned();
    out = out.replace("...", "…");
    out = normalize_quotes(&out);
    if !out.contains('«')
        && !out.trim_start().starts_with('—')
        && !out.trim_start().starts_with('–')
        && out.contains('„')
    {
        out = DANGLING_GERMAN_QUOTES_RE
            .replace_all(&out, "«$1»")
            .into_owned();
    }
    out = SPACE_EMDASH.replace_all(&out, "\u{00a0}— ").into_owned();
    out = PREPOSITION_SPACE
        .replace_all(&out, "$1$2\u{00a0}$3")
        .into_owned();
    out = apply_yo_policy(&out, yo_policy);
    out = EXTRA_NEWLINES.replace_all(&out, "\n\n").into_owned();

    // Remove only caps echo lines (never dialogue lines / intentional refrains).
    let mut final_lines: Vec<&str> = Vec::new();
    let mut prev_norm: Option<String> = None;
    for line in out.lines() {
        let stripped = line.trim();
        let is_dialogue = stripped.starts_with('—')
            || stripped.starts_with('–')
            || stripped.starts_with('-')
            || stripped.starts_with('«')
            || stripped.starts_with('"');
        if let Some(prev) = prev_norm.as_deref()
            && !stripped.is_empty()
            && !is_dialogue
        {
            let this_norm = COLLAPSE_WS
                .replace_all(&stripped.to_lowercase(), " ")
                .into_owned();
            let is_caps_echo = stripped.chars().count() < prev.chars().count() / 2
                && stripped == stripped.to_uppercase()
                && prev.starts_with(&this_norm);
            if is_caps_echo {
                continue;
            }
        }
        final_lines.push(line);
        if !stripped.is_empty() {
            prev_norm = Some(
                COLLAPSE_WS
                    .replace_all(&stripped.to_lowercase(), " ")
                    .into_owned(),
            );
        }
    }
    final_lines.join("\n").trim_end().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypographyIssue {
    pub code: &'static str,
    pub snippet: String,
}

fn first_missing_close_dash(text: &str) -> Option<String> {
    for raw_line in text.lines() {
        let trimmed = raw_line.trim_start();
        let Some(body) = trimmed
            .strip_prefix("— ")
            .or_else(|| trimmed.strip_prefix("– "))
        else {
            continue;
        };
        if body.trim().is_empty() {
            continue;
        }
        // Speech attribution glued after a comma/terminator without `— `.
        for m in CYR_WORD_RE.find_iter(body) {
            let verb_lower = m.as_str().to_lowercase();
            if SPEECH_ATTRIBUTION_VERBS.contains(&verb_lower.as_str()) {
                let before = body[..m.start()].trim_end();
                if before.is_empty() {
                    continue;
                }
                let preceded_by_dash = before
                    .chars()
                    .next_back()
                    .is_some_and(|c| matches!(c, '—' | '–'));
                let asked_in_dialogue = body[m.end()..]
                    .trim_start()
                    .chars()
                    .next()
                    .is_some_and(|c| matches!(c, '?' | '!'));
                if !preceded_by_dash && !asked_in_dialogue {
                    return Some(raw_line.trim().chars().take(120).collect());
                }
            }
        }
        // `— Ладно. Сте-Этьен лежала…` — author clause after a dialogue terminator.
        let chars: Vec<(usize, char)> = body.char_indices().collect();
        for (pos, &(_idx, ch)) in chars.iter().enumerate() {
            if !matches!(ch, '.' | '!' | '?' | '…') {
                continue;
            }
            let mut next_pos = pos + 1;
            while next_pos < chars.len() && chars[next_pos].1.is_whitespace() {
                next_pos += 1;
            }
            if next_pos >= chars.len() {
                continue;
            }
            let next_idx = chars[next_pos].0;
            let next_ch = chars[next_pos].1;
            if matches!(next_ch, '—' | '–' | '-') {
                continue;
            }
            let tokens: Vec<&str> = CYR_WORD_RE
                .find_iter(&body[next_idx..])
                .map(|m| m.as_str())
                .take(5)
                .collect();
            if tokens.is_empty() {
                continue;
            }
            let first_lowercase = tokens[0].chars().next().is_some_and(char::is_lowercase);
            let name_then_verb = tokens.iter().skip(1).any(|tok| {
                let lower = tok.to_lowercase();
                !matches!(lower.as_str(), "и" | "а" | "но")
                    && (lower.ends_with("ла")
                        || lower.ends_with("ил")
                        || lower.ends_with("ыл")
                        || lower.ends_with("ел")
                        || lower.ends_with("ал")
                        || lower.ends_with("ул")
                        || lower.ends_with("ол"))
                    && tok.chars().next().is_some_and(char::is_lowercase)
            });
            if first_lowercase || name_then_verb {
                return Some(raw_line.trim().chars().take(120).collect());
            }
        }
    }
    None
}

pub fn check_typography(text: &str) -> Vec<TypographyIssue> {
    let mut issues = Vec::new();
    if let Some(m) = INVISIBLE_UNICODE.find(text) {
        issues.push(TypographyIssue {
            code: "TYPO-08",
            snippet: format!(
                "invisible char U+{:04X}",
                m.as_str().chars().next().unwrap_or('\0') as u32
            ),
        });
    }
    if let Some(m) = STRAIGHT_QUOTE_CYR.find(text) {
        issues.push(TypographyIssue {
            code: "TYPO-01",
            snippet: m.as_str().to_string(),
        });
    }
    if let Some(m) = ASCII_ELLIPSIS.find(text) {
        issues.push(TypographyIssue {
            code: "TYPO-04",
            snippet: m.as_str().to_string(),
        });
    }
    if let Some(m) = HYPHEN_DASH.find(text) {
        issues.push(TypographyIssue {
            code: "TYPO-02",
            snippet: m.as_str().to_string(),
        });
    }
    if let Some(m) = GLUED_EMDASH.find(text) {
        issues.push(TypographyIssue {
            code: "TYPO-GLUED-DASH",
            snippet: m.as_str().to_string(),
        });
    }
    if let Some(m) = SPACE_BEFORE_PUNCT.find(text) {
        issues.push(TypographyIssue {
            code: "TYPO-SPACE-PUNCT",
            snippet: m.as_str().to_string(),
        });
    }
    if let Some(m) = INLINE_DIALOGUE_RE.find(text) {
        issues.push(TypographyIssue {
            code: "TYPO-INLINE-DIALOGUE",
            snippet: m.as_str().to_string(),
        });
    }
    if let Some(snippet) = first_missing_close_dash(text) {
        issues.push(TypographyIssue {
            code: "TYPO-MISSING-CLOSE-DASH",
            snippet,
        });
    }
    if let Some(m) = DIALOGUE_IN_QUOTES_RE.find(text) {
        issues.push(TypographyIssue {
            code: "TYPO-DIALOGUE-IN-QUOTES",
            snippet: m.as_str().chars().take(120).collect(),
        });
    }
    // Advisory only: `был человеком, который` / `стал человеком, который`
    // are calques, but rewriting them unconditionally changes meaning.
    if let Some(m) = CALQUE_MAN_WHO.find(text) {
        issues.push(TypographyIssue {
            code: "HINT-CALQUE-MAN-WHO",
            snippet: m.as_str().to_string(),
        });
    }
    if let Some(m) = CALQUE_BECAME_MAN_WHO.find(text) {
        issues.push(TypographyIssue {
            code: "HINT-CALQUE-BECAME-MAN-WHO",
            snippet: m.as_str().to_string(),
        });
    }
    issues
}

fn is_cyrillic_canon(value: &str) -> bool {
    value
        .chars()
        .any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
}

fn latin_name_pair_usable(latin: &str, cyrillic: &str) -> bool {
    let key = latin.trim();
    let canon = cyrillic.trim();
    key.chars().count() >= 6
        && is_cyrillic_canon(canon)
        && key
            .chars()
            .all(|c| c.is_ascii_alphabetic() || c == ' ' || c == '-' || c == '\'')
}

/// Common English words that double as given names/surnames. Auto-replacing
/// them blindly (`Rose` → `Роуз`) corrupts ordinary prose, so they stay
/// advisory-only (`check_latin_name_leaks` still flags them).
const AMBIGUOUS_LATIN_COMMON_WORDS: &[&str] = &[
    "angel", "art", "bill", "bob", "carter", "chase", "cole", "cody", "dawn", "dean", "drew",
    "dylan", "faith", "frank", "glen", "grace", "grant", "hope", "hunter", "jack", "joy", "kyle",
    "lance", "logan", "mark", "mason", "may", "miles", "neil", "page", "parker", "paul", "reed",
    "river", "rose", "sean", "seth", "stone", "storm", "summer", "todd", "tyler", "wade",
    "walker", "ward", "wayne", "will", "winter",
];

fn latin_name_pair_ambiguous(latin: &str, pairs: &[(String, String)], text: &str) -> bool {
    let key = latin.trim().to_lowercase();
    if AMBIGUOUS_LATIN_COMMON_WORDS.contains(&key.as_str()) {
        return true;
    }
    let mut canonicals: Vec<String> = pairs
        .iter()
        .filter(|(l, _)| l.trim().to_lowercase() == key)
        .map(|(_, c)| c.trim().to_lowercase())
        .collect();
    canonicals.sort();
    canonicals.dedup();
    if canonicals.len() > 1 {
        return true;
    }
    // If the lowercase form already occurs in the text, the capitalized token
    // may be a sentence-initial common word rather than the proper name.
    Regex::new(&format!(r"(?u)\b{}\b", regex::escape(&key)))
        .is_ok_and(|re| re.is_match(text))
}

/// Safe post-processing for exact Nominative Latin name leaks (`Garveneer` →
/// `Гарвенир`). Only pairs with a Cyrillic canonical name and a Latin key of
/// at least 6 characters are eligible; oblique forms such as `Garveneerа` or
/// `Garveneer’а` are deliberately left untouched for `check_latin_name_leaks`
/// to flag as `GLOSSARY-FORBIDDEN`.
pub fn fix_latin_name_leaks(text: &str, pairs: &[(String, String)]) -> String {
    if text.is_empty() || pairs.is_empty() {
        return text.to_string();
    }
    let mut out = text.to_string();
    for (latin, cyrillic) in pairs {
        if !latin_name_pair_usable(latin, cyrillic) {
            continue;
        }
        if latin_name_pair_ambiguous(latin, pairs, text) {
            continue;
        }
        let key = latin.trim();
        let canon = cyrillic.trim();
        let escaped = regex::escape(key);
        let Ok(re) = Regex::new(&format!(r"(?u)\b{escaped}\b")) else {
            continue;
        };
        let mut rebuilt = String::with_capacity(out.len());
        let mut last = 0usize;
        for m in re.find_iter(&out) {
            let prev_char = out[..m.start()].chars().next_back();
            let next_char = out[m.end()..].chars().next();
            if matches!(prev_char, Some('\'' | '’')) || matches!(next_char, Some('\'' | '’')) {
                continue;
            }
            rebuilt.push_str(&out[last..m.start()]);
            rebuilt.push_str(canon);
            last = m.end();
        }
        if last > 0 {
            rebuilt.push_str(&out[last..]);
            out = rebuilt;
        }
    }
    out
}

/// Flag leftover Latin names (including oblique forms `Garveneerа`/`Garveneer’а`)
/// as `GLOSSARY-FORBIDDEN` when a Cyrillic canonical form exists.
pub fn check_latin_name_leaks(text: &str, pairs: &[(String, String)]) -> Vec<RuQaFinding> {
    if text.trim().is_empty() || pairs.is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for (latin, cyrillic) in pairs {
        if !latin_name_pair_usable(latin, cyrillic) {
            continue;
        }
        let key = latin.trim();
        let canon = cyrillic.trim();
        let escaped = regex::escape(key);
        let Ok(re) = Regex::new(&format!(r"(?iu)\b{escaped}(?:['’]?[а-яё]{{0,4}})\b")) else {
            continue;
        };
        for m in re.find_iter(text) {
            let hit = m.as_str();
            let oblique = hit.chars().count() > key.chars().count();
            findings.push(RuQaFinding {
                code: "GLOSSARY-FORBIDDEN".into(),
                dimension: MqmDimension::Terminology,
                severity: Severity::Error,
                message: if oblique {
                    format!(
                        "Latin oblique form '{hit}' for canonical '{canon}'; inflect the Cyrillic form instead"
                    )
                } else {
                    format!(
                        "Latin name leak '{hit}' for canonical '{canon}' (run fix_latin_name_leaks)"
                    )
                },
                snippet: hit.to_string(),
            });
        }
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f37_negative_numbers_are_not_dashes() {
        let out = postprocess_russian_text("Температура была -5 градусов, а ниже -0.5 и -40 °C.");
        assert!(out.contains("-5 градусов"));
        assert!(out.contains("-0.5"));
        assert!(out.contains("-40 °C"));
        assert_eq!(postprocess_russian_text("-Привет"), "— Привет");
    }

    #[test]
    fn f38_dialogue_replies_and_refrains_are_preserved() {
        assert_eq!(postprocess_russian_text("— Да.\n— Да."), "— Да.\n— Да.");
        let refrain = "Он ей сказал: я вернусь.\nЯ вернусь.";
        assert_eq!(postprocess_russian_text(refrain), refrain);
    }

    #[test]
    fn audit_typography_fixes_bezs_accent_german_quotes_and_inline() {
        assert_eq!(
            postprocess_russian_text("В безсветной бездне я его наду́ю."),
            "В\u{00a0}бессветной бездне я его наду́ю."
        );
        assert_eq!(
            postprocess_russian_text("Он сказал: „Спецпроектов“."),
            "Он сказал: «Спецпроектов»."
        );
        let inline = check_typography("Она кивнула. — Ладно. — Пошли.");
        assert!(inline.iter().any(|i| i.code == "TYPO-INLINE-DIALOGUE"));
    }

    #[test]
    fn f39_lit15_possessive_work_is_not_deleted() {
        assert_eq!(
            postprocess_russian_text("Он любит свою работу."),
            "Он любит свою работу."
        );
        assert_eq!(
            postprocess_russian_text("Он ненавидел свою работу, а не мою."),
            "Он ненавидел свою работу, а не мою."
        );
        // Shroud regression: repair stray Latin homoglyphs inside Cyrillic
        // words (`Тиморaй` with Latin `a`), leaving `NASA` and `dошёл` intact.
        assert_eq!(
            postprocess_russian_text("Я видела Тиморaй и NASA, а он dошёл."),
            "Я видела Тиморай и NASA, а он dошёл."
        );
    }

    #[test]
    fn lit15_quotes_ellipsis_nbsp_and_yo_policy() {
        assert_eq!(
            postprocess_russian_text("Он сказал...и тишина"),
            "Он сказал…и тишина"
        );
        assert_eq!(
            postprocess_russian_text("\"Он сказал: \"Привет\"\""),
            "«Он сказал: „Привет“»"
        );
        let out = postprocess_russian_text("Он был в доме — там.");
        assert!(out.contains("в\u{00a0}доме"), "{out:?}");
        assert!(out.contains("\u{00a0}— "), "{out:?}");
        assert_eq!(
            postprocess_russian_text_with_yo("Еще черный лес.", YoPolicy::Force),
            "Ещё чёрный лес."
        );
        assert_eq!(
            postprocess_russian_text_with_yo("Ещё чёрный лес.", YoPolicy::Strip),
            "Еще черный лес."
        );
    }

    #[test]
    fn lit21_typography_catches_uppercase_digits_and_line_start() {
        let issues = check_typography("В 1991 – году ...и тишина \"1984\"");
        let codes: Vec<&str> = issues.iter().map(|i| i.code).collect();
        assert!(codes.contains(&"TYPO-02"), "{codes:?}");
        assert!(codes.contains(&"TYPO-04"), "{codes:?}");
        assert!(codes.contains(&"TYPO-01"), "{codes:?}");
    }

    #[test]
    fn w2_06_missing_close_dash_and_dialogue_in_quotes() {
        let bad = check_typography("— Ну да, сказала она.");
        assert!(
            bad.iter().any(|i| i.code == "TYPO-MISSING-CLOSE-DASH"),
            "{bad:?}"
        );
        let bad_name = check_typography("— Ладно. Сте-Этьен лежала у окна.");
        assert!(
            bad_name.iter().any(|i| i.code == "TYPO-MISSING-CLOSE-DASH"),
            "{bad_name:?}"
        );
        let clean = check_typography("— Ну да, — сказала она.");
        assert!(
            !clean.iter().any(|i| i.code == "TYPO-MISSING-CLOSE-DASH"),
            "{clean:?}"
        );
        let quotes = check_typography("«Он сказал: „Привет“.»");
        assert!(
            quotes.iter().any(|i| i.code == "TYPO-DIALOGUE-IN-QUOTES"),
            "{quotes:?}"
        );
    }

    #[test]
    fn w2_07_latin_name_leak_fix_nominative_only() {
        let pairs = vec![("Garveneer".to_string(), "Гарвенир".to_string())];
        assert_eq!(
            fix_latin_name_leaks("Мы вернулись на Garveneer.", &pairs),
            "Мы вернулись на Гарвенир."
        );
        let oblique = "Мы вернулись на Garveneer’а.";
        assert_eq!(fix_latin_name_leaks(oblique, &pairs), oblique);
        assert_eq!(
            fix_latin_name_leaks("Мы вернулись на Garveneerа.", &pairs),
            "Мы вернулись на Garveneerа."
        );
        let flagged = check_latin_name_leaks(oblique, &pairs);
        assert!(
            flagged.iter().any(|f| f.code == "GLOSSARY-FORBIDDEN"),
            "{flagged:?}"
        );
        // Short Latin keys (< 6) are never touched.
        let short = vec![("Pod".to_string(), "Капсула".to_string())];
        assert_eq!(fix_latin_name_leaks("Pod here.", &short), "Pod here.");
    }

    #[test]
    fn t_a03_dialogue_hyphen_strict_accents_and_calque_hints() {
        let untouched = "Ключ -v, выражение -x, число -20 и за́мок.";
        assert_eq!(postprocess_russian_text(untouched), untouched);
        assert_eq!(
            postprocess_russian_text("-Привет, — сказал он."),
            "— Привет,\u{00a0}— сказал он."
        );
        let man = "Он был человеком, который знал.";
        assert_eq!(postprocess_russian_text(man), man);
        let hints = check_typography(man);
        assert!(
            hints.iter().any(|i| i.code == "HINT-CALQUE-MAN-WHO"),
            "{hints:?}"
        );
        // Idempotency: a second pass must be byte-identical.
        for sample in [untouched, "-Привет, — сказал он.", man] {
            let once = postprocess_russian_text(sample);
            assert_eq!(postprocess_russian_text(&once), once, "{sample:?}");
        }
    }

    #[test]
    fn t_a03_ambiguous_latin_names_are_not_auto_replaced() {
        let conflicting = vec![
            ("Garveneer".to_string(), "Гарвенир".to_string()),
            ("Garveneer".to_string(), "Гарвенира".to_string()),
        ];
        assert_eq!(
            fix_latin_name_leaks("Мы вернулись на Garveneer.", &conflicting),
            "Мы вернулись на Garveneer."
        );
        let common = vec![("Rose".to_string(), "Роуз".to_string())];
        assert_eq!(
            fix_latin_name_leaks("Rose looked at the rose.", &common),
            "Rose looked at the rose."
        );
        assert_eq!(
            fix_latin_name_leaks("Rose smiled.", &common),
            "Rose smiled."
        );
        // Unambiguous invented names still get fixed.
        let unique = vec![("Garveneer".to_string(), "Гарвенир".to_string())];
        assert_eq!(
            fix_latin_name_leaks("Мы вернулись на Garveneer.", &unique),
            "Мы вернулись на Гарвенир."
        );
    }
}
