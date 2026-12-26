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
    None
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
}
