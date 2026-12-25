//! Safe Russian post-processing & typography checks ported from
//! `d:\translator\new` (`_postprocess_russian_text`) and `Crabbb/book-translate`.

use regex::Regex;
use std::sync::LazyLock;

static DIALOGUE_HYPHEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)(^|[ \t]+)-([^0-9\s—\-])").expect("valid regex"));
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
    Regex::new(r"[\u{200b}\u{200c}\u{200d}\u{feff}\u{2060}\u{200e}\u{200f}\u{0300}\u{0301}]")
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
    out = CALQUE_MAN_WHO
        .replace_all(&out, "был тем, кто")
        .into_owned();
    out = CALQUE_BECAME_MAN_WHO
        .replace_all(&out, "стал тем, кто")
        .into_owned();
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
    issues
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
            "В\u{00a0}бессветной бездне я его надую."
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
}
