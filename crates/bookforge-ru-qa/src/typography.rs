//! Safe Russian post-processing & typography checks ported from
//! `d:\translator\new` (`_postprocess_russian_text`) and `Crabbb/book-translate`.

use regex::Regex;
use std::sync::LazyLock;

static DIALOGUE_HYPHEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)(^|[ \t]+)-([^\s—\-])").expect("valid regex"));
static CALQUE_MAN_WHO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"был\s+человеком\s*,?\s+который").expect("valid regex"));
static CALQUE_BECAME_MAN_WHO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"стал\s+человеком\s*,?\s+который").expect("valid regex"));
static POSSESSIVE_HEAD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"свою\s+голову\b").expect("valid regex"));
static POSSESSIVE_HANDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"свои\s+руки\b").expect("valid regex"));
static POSSESSIVE_WORK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"свою\s+работу\b").expect("valid regex"));
static SPACE_BEFORE_PUNCT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[ \t]+([,.!?;:])").expect("valid regex"));
static EXTRA_NEWLINES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\n{3,}").expect("valid regex"));
static COLLAPSE_WS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("valid regex"));
static INVISIBLE_UNICODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\u{200b}\u{200c}\u{200d}\u{feff}\u{2060}\u{200e}\u{200f}]").expect("valid regex")
});
static STRAIGHT_QUOTE_CYR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""[А-Яа-яЁё]|[А-Яа-яЁё]""#).expect("valid regex"));
static ASCII_ELLIPSIS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[А-Яа-яЁё]\.\.\.").expect("valid regex"));
static HYPHEN_DASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[а-яё] (?:--?|–) [а-яё]").expect("valid regex"));
static GLUED_EMDASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[А-Яа-яЁё]—[А-Яа-яЁё]").expect("valid regex"));

/// Safe, non-destructive Russian typography & artifact cleanup.
/// Preserves spaces around em-dashes (` — `).
pub fn postprocess_russian_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }

    let kept_lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().starts_with("[СБОЙ:"))
        .collect();
    let mut out = kept_lines.join("\n");

    out = INVISIBLE_UNICODE.replace_all(&out, "").into_owned();
    out = DIALOGUE_HYPHEN.replace_all(&out, "$1— $2").into_owned();
    out = CALQUE_MAN_WHO
        .replace_all(&out, "был тем, кто")
        .into_owned();
    out = CALQUE_BECAME_MAN_WHO
        .replace_all(&out, "стал тем, кто")
        .into_owned();
    out = POSSESSIVE_HEAD.replace_all(&out, "голову").into_owned();
    out = POSSESSIVE_HANDS.replace_all(&out, "руки").into_owned();
    out = POSSESSIVE_WORK.replace_all(&out, "работу").into_owned();
    out = SPACE_BEFORE_PUNCT.replace_all(&out, "$1").into_owned();
    out = EXTRA_NEWLINES.replace_all(&out, "\n\n").into_owned();

    // Remove dangling short echo lines duplicating the previous paragraph.
    let mut final_lines: Vec<&str> = Vec::new();
    let mut prev_norm: Option<String> = None;
    for line in out.lines() {
        let stripped = line.trim();
        if let Some(prev) = prev_norm.as_deref()
            && !stripped.is_empty()
        {
            let this_norm = COLLAPSE_WS
                .replace_all(&stripped.to_lowercase(), " ")
                .into_owned();
            let is_caps_echo = stripped.chars().count() < prev.chars().count() / 2
                && stripped == stripped.to_uppercase()
                && prev.starts_with(&this_norm);
            let is_short_dup = stripped.chars().count() <= 40 && prev.contains(&this_norm);
            if is_caps_echo || is_short_dup {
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
    issues
}
