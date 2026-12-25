//! Mixed-alphabet slip detection (`NW15D/sunny-narrator`), unexpected foreign
//! words, prompt-leak detection (`Biga73/translator`), and AI chat artifact
//! detection (`Crabbb/book-translate` CHAT-01 / CHAT-02).

use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

static WORD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\W\d_]+").expect("valid regex"));
static PLACEHOLDER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[\[TAG_\d+\]\]|<[^>]+>|⟦/?\d+⟧|https?://\S+").expect("valid regex")
});
static PROMPT_LEAK_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)памят[ьи]\s+(?:о\s+книге|книги|переводов)|book\s+memory|must\s+be\s+followed|следует\s+соблюдать\s+точно|соблюдать\s+(?:точно|строго)|SOURCE\s+English,\s+TO\s+TRANSLATE|END\s+OF\s+SOURCE",
    )
    .expect("valid regex")
});
static CHAT_ARTIFACT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\bконечно!|\bотличный вопрос|\bрад помочь|\bнадеюсь,?\s+(?:это|что это)\b[^.!?\n]{0,20}полезн|\bдавайте разбер[её]мся|\bхотите,?\s+чтобы я\b|\bесли нужно,?\s+(?:я )?могу\b|:contentReference|oai_citation|oaicite|utm_source=(?:chatgpt|openai)|turn\d+(?:search|fetch|file)\d+|citeturn|【\d+|</?think>|\[citation:\d+\]|вот (?:мой |ваш )?перевод|here is the translation|как ии|as an ai",
    )
    .expect("valid regex")
});

fn is_cyrillic(c: char) -> bool {
    matches!(c, '\u{0400}'..='\u{052F}' | '\u{2DE0}'..='\u{2DFF}' | '\u{A640}'..='\u{A69F}')
}

fn is_ascii_latin(c: char) -> bool {
    c.is_ascii_alphabetic()
}

fn is_whitelisted_latin(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    if matches!(lower.as_str(), "magnum" | "opus" | "vs" | "ok") {
        return true;
    }
    let len = word.chars().count();
    (2..=5).contains(&len) && word.chars().all(|c| c.is_ascii_uppercase())
}

fn mask_markup(text: &str) -> String {
    PLACEHOLDER_RE.replace_all(text, " ").into_owned()
}

/// Finds words mixing Cyrillic and Latin letters inside the same token (`dошло`, `Gород`).
pub fn find_mixed_words(text: &str, protected: &HashSet<String>) -> Vec<String> {
    let masked = mask_markup(text);
    let mut out = Vec::new();
    for m in WORD_RE.find_iter(&masked) {
        let w = m.as_str();
        if protected.contains(&w.to_lowercase()) {
            continue;
        }
        let has_cyr = w.chars().any(is_cyrillic);
        let has_lat = w.chars().any(is_ascii_latin);
        if has_cyr && has_lat {
            out.push(w.to_string());
        }
    }
    out
}

/// Finds whole unexpected Latin words inside Russian prose (excluding acronyms & glossary entries).
pub fn find_unexpected_latin_words(text: &str, protected: &HashSet<String>) -> Vec<String> {
    let masked = mask_markup(text);
    let mut out = Vec::new();
    for m in WORD_RE.find_iter(&masked) {
        let w = m.as_str();
        if !w.chars().all(is_ascii_latin) {
            continue;
        }
        if protected.contains(&w.to_lowercase()) || is_whitelisted_latin(w) {
            continue;
        }
        out.push(w.to_string());
    }
    out
}

pub fn find_prompt_leaks(text: &str) -> Vec<String> {
    PROMPT_LEAK_RE
        .find_iter(text)
        .map(|m| m.as_str().to_string())
        .collect()
}

pub fn find_chat_artifacts(text: &str) -> Vec<String> {
    CHAT_ARTIFACT_RE
        .find_iter(text)
        .map(|m| m.as_str().to_string())
        .collect()
}
