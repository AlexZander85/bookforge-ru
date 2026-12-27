use bookforge_core::marker::{marker_structure_error, strip_marker_tokens};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditRisk {
    Grammar,
    Style,
    Meaning,
    Wordplay,
}

impl EditRisk {
    pub fn from_category(category: &str) -> Self {
        match category.trim().to_ascii_lowercase().as_str() {
            "grammar" | "spelling" | "typography" | "punctuation" => Self::Grammar,
            "style" | "fluency" => Self::Style,
            "wordplay" | "idiom" | "metaphor" | "allusion" => Self::Wordplay,
            _ => Self::Meaning,
        }
    }

    pub fn threshold(self) -> f64 {
        match self {
            Self::Grammar => 0.50,
            Self::Style => 0.80,
            Self::Meaning => 0.90,
            Self::Wordplay => 0.95,
        }
    }

    pub fn permits(self, confidence: f64, user_floor: f64) -> bool {
        (0.0..=1.0).contains(&confidence)
            && (0.0..=1.0).contains(&user_floor)
            && confidence >= user_floor
            && confidence > self.threshold()
    }
}

// Compare complete blocks so a patch inside a tag or numeric token cannot bypass the guard.
static PROTECTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)<[^<>]*>|https?://\S+|[+−–—-]?\d+(?:[.,:/]\d+)*(?:[%‰]|[kmbкм])?").unwrap()
});
static NEGATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?iu)\b(?:не|нет|ни|никто|ничто|никогда|нельзя|без)\b").unwrap());
static PLACEHOLDER_LEAK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-zА-Яа-яЁё]\$\d|__PROTECT_\d+__|\{\{|\}\}").unwrap()
});
static DOUBLED_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?iu)[а-яёa-z]{1,20}").unwrap());

const EXPRESSIVE_DOUBLES: &[&str] = &[
    "да", "нет", "вот", "еле", "чуть", "тихо", "быстро", "далеко", "очень", "как", "же", "ну",
    "ой", "ах", "эх", "ха", "ура", "that", "had",
];
const ALWAYS_DOUBLE_DEFECTS: &[&str] = &[
    "в", "во", "на", "с", "со", "к", "ко", "о", "об", "по", "из", "от", "до", "за", "у", "и", "не",
    "ни", "он", "ты", "мы", "вы",
];
const DELIMITER_PAIRS: [(char, char); 5] = [('(', ')'), ('[', ']'), ('{', '}'), ('«', '»'), ('„', '“')];

fn doubled_word_defects(text: &str) -> usize {
    let tokens: Vec<_> = DOUBLED_WORD_RE.find_iter(text).collect();
    let mut count = 0;
    for pair in tokens.windows(2) {
        let left = pair[0].as_str();
        let right = pair[1].as_str();
        let left_lower = left.to_lowercase();
        if left_lower != right.to_lowercase() {
            continue;
        }
        let between = &text[pair[0].end()..pair[1].start()];
        if between.is_empty() || !between.chars().all(char::is_whitespace) {
            continue;
        }
        if EXPRESSIVE_DOUBLES.contains(&left_lower.as_str()) {
            continue;
        }
        if ALWAYS_DOUBLE_DEFECTS.contains(&left_lower.as_str())
            || left_lower.chars().count() >= 3
        {
            count += 1;
        }
    }
    count
}

fn delimiter_imbalance(text: &str, open: char, close: char) -> isize {
    let opens = text.chars().filter(|&c| c == open).count() as isize;
    let closes = text.chars().filter(|&c| c == close).count() as isize;
    (opens - closes).abs()
}

fn punctuation_debris(text: &str) -> usize {
    let masked = PROTECTED.replace_all(text, " ").into_owned();
    let mut count = masked.matches(",,").count()
        + masked.matches(" ,").count()
        + masked.matches(" .").count()
        + masked.matches(" ;").count()
        + masked.matches(" :").count();
    let chars: Vec<char> = masked.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '.' {
            let start = index;
            while index < chars.len() && chars[index] == '.' {
                index += 1;
            }
            if index - start == 2 {
                count += 1;
            }
        } else {
            index += 1;
        }
    }
    count
}

/// Read-only mechanical veto for LLM patch output: only *newly introduced*
/// defects count, so a patch touching existing prose quirks stays allowed.
pub fn sentence_looks_broken_ru(before: &str, after: &str) -> Option<&'static str> {
    if PLACEHOLDER_LEAK.find_iter(after).count() > PLACEHOLDER_LEAK.find_iter(before).count() {
        return Some("new placeholder or template leak");
    }
    if doubled_word_defects(after) > doubled_word_defects(before) {
        return Some("new doubled word");
    }
    if DELIMITER_PAIRS
        .iter()
        .any(|&(open, close)| delimiter_imbalance(after, open, close) > delimiter_imbalance(before, open, close))
    {
        return Some("new delimiter imbalance");
    }
    if punctuation_debris(after) > punctuation_debris(before) {
        return Some("new punctuation debris");
    }
    None
}

pub fn edit_violation(before: &str, after: &str) -> Option<&'static str> {
    if strip_marker_tokens(after).trim().is_empty() {
        return Some("empty result");
    }
    if marker_structure_error(after).is_some()
        || !PROTECTED
            .find_iter(before)
            .map(|m| m.as_str())
            .eq(PROTECTED.find_iter(after).map(|m| m.as_str()))
        || before.matches(['<', '>']).count() != after.matches(['<', '>']).count()
    {
        return Some("changed markup, number or URL");
    }
    if !NEGATION
        .find_iter(before)
        .map(|m| m.as_str().to_lowercase())
        .eq(NEGATION.find_iter(after).map(|m| m.as_str().to_lowercase()))
    {
        return Some("changed negation");
    }
    sentence_looks_broken_ru(before, after)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_utility_and_user_floor() {
        assert!(!EditRisk::Style.permits(0.8, 0.65));
        assert!(EditRisk::Style.permits(0.81, 0.65));
        assert!(!EditRisk::Style.permits(0.81, 0.85));
        for score in [f64::NAN, -0.1, 1.1, f64::INFINITY] {
            assert!(!EditRisk::Grammar.permits(score, 0.0));
            assert!(!EditRisk::Grammar.permits(1.0, score));
        }
    }

    #[test]
    fn protected_edits_require_review() {
        for (old, new) in [
            ("Я <m1>не</m1> вернусь.", "Я вернусь."),
            ("Не вернусь", "Вернусь"),
            ("Температура −20", "Температура 20"),
            ("Сайт https://a.ru", "Сайт https://b.ru"),
            ("<m1>Один</m1>", "<m1></m1>"),
            ("<m1>Один</m1>", "<m1>Один</m2>"),
            ("Готов", "  "),
        ] {
            assert!(edit_violation(old, new).is_some(), "{old}");
        }
        assert_eq!(
            edit_violation("Я <m1>сказал</m1> 25.", "Я <m1>сказала</m1> 25."),
            None
        );
    }

    #[test]
    fn veto01_sentence_looks_broken_ru_rejects_only_new_defects() {
        // New doubled preposition/particle or long word is vetoed; pre-existing stays allowed.
        assert!(sentence_looks_broken_ru("Он пошёл в дом.", "Он пошёл в в дом.").is_some());
        assert!(sentence_looks_broken_ru("В доме тихо.", "В в доме тихо.").is_some());
        assert!(sentence_looks_broken_ru("Не хочу идти.", "Не не хочу идти.").is_some());
        assert!(sentence_looks_broken_ru("Он сказал.", "Он он сказал.").is_some());
        assert!(sentence_looks_broken_ru("Он сказал, что пришёл.", "Он сказал сказал, что пришёл.").is_some());
        assert!(sentence_looks_broken_ru("Он пошёл в в дом.", "Он пошёл в в дом.").is_none());
        assert!(edit_violation("Он пошёл в дом.", "Он пошёл в в дом.").is_some());
        // Expressive doubles are not defects.
        assert!(sentence_looks_broken_ru("Он тихо ждал.", "Он тихо тихо ждал.").is_none());
        assert!(sentence_looks_broken_ru("Ну ладно.", "Ну ну ладно.").is_none());
        // Template/placeholder leaks.
        assert!(sentence_looks_broken_ru("Он пришёл.", "Он {{пришёл}}.").is_some());
        assert!(sentence_looks_broken_ru("Он пришёл.", "Он __PROTECT_7__ пришёл.").is_some());
        // Only newly imbalanced delimiters veto; fixing one is fine.
        assert!(sentence_looks_broken_ru("Он раскрыл «книгу и ушёл.", "Он раскрыл «книгу» и ушёл.").is_none());
        assert!(sentence_looks_broken_ru("Он ушёл.", "Он (ушёл.").is_some());
        // Punctuation debris, while ellipsis and protected URLs/numbers stay quiet.
        assert!(sentence_looks_broken_ru("Он ушёл домой.", "Он ушёл , домой.").is_some());
        assert!(sentence_looks_broken_ru("Он ушёл домой.", "Он ушёл,, домой.").is_some());
        assert!(sentence_looks_broken_ru("Он ушёл домой.", "Он ушёл... домой.").is_none());
        assert!(sentence_looks_broken_ru("Он ушёл домой.", "Он ушёл https://a.ru домой.").is_none());
        assert!(sentence_looks_broken_ru("Цена 20.5 руб.", "Цена 20.5 руб.").is_none());
    }
}
