//! Connects `bookforge_ru_qa::prompts_ru` (our preserved Russian literary &
//! nonfiction instructions, negative anti-slop rules, 8 genre few-shots, and
//! `sunny-narrator` verb-form gender rules) into BookForge's live prompt
//! rendering path — strictly when translating into Russian (`target = ru`).

use bookforge_ru_qa::{
    INSTRUCT_FICTION_FULL, INSTRUCT_NONFICTION_FULL, NEGATIVE_RULES_BLOCK, few_shot_for_subgenre,
};

pub fn is_russian_target(target_language: &str) -> bool {
    let low = target_language.trim().to_ascii_lowercase();
    let primary = low.split(['-', '_']).next().unwrap_or("");
    matches!(primary, "ru" | "rus" | "russian") || low.contains("русск")
}

/// Static Russian editorial addendum appended to the system prompt (stable
/// across all segments/batches of a book so provider prefix caching stays hot).
pub fn russian_system_addendum(style_hint: &str) -> String {
    let low = style_hint.to_ascii_lowercase();
    let is_nonfiction = low.contains("nonfiction")
        || low.contains("non-fiction")
        || low.contains("biography")
        || low.contains("memoir")
        || low.contains("science")
        || low.contains("business")
        || low.contains("journalism")
        || low.contains("finance");
    let genre_block = if is_nonfiction {
        INSTRUCT_NONFICTION_FULL
    } else {
        INSTRUCT_FICTION_FULL
    };
    let few_shot = if is_nonfiction {
        format!("\n\n{}", few_shot_for_subgenre(style_hint))
    } else {
        String::new()
    };
    format!(
        "\n\n[RU LITERARY & EDITORIAL CONTRACT]\n\
{genre_block}\n\n\
{NEGATIVE_RULES_BLOCK}\n\n\
GENDER & TYPOGRAPHY (STRICT):\n\
- Match every character's grammatical gender in ALL past-tense verbs, participles, adjectives, and pronouns (e.g. «Вашти — она (сказала)», «Артон — он (сказал)»).\n\
- Use Russian typographic quotes «…» (nested „…“), ellipsis …, and em-dash with spaces « — » (dialogue line starts with «— »).\n\
- Preserve exact inline markers and never emit English words inside Russian words (avoid mixed-alphabet slips like «dошло»).{few_shot}"
    )
}

pub fn inject_ru_system_addendum(system: &mut String, target_language: &str, style_hint: &str) {
    if !is_russian_target(target_language) {
        return;
    }
    if system.contains("[RU LITERARY & EDITORIAL CONTRACT]") {
        return;
    }
    system.push_str(&russian_system_addendum(style_hint));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injects_only_for_russian_targets_and_is_idempotent() {
        let mut fr = "Base system".to_string();
        inject_ru_system_addendum(&mut fr, "fr", "");
        assert_eq!(fr, "Base system");

        let mut ru = "Base system".to_string();
        inject_ru_system_addendum(&mut ru, "ru", "nonfiction science");
        assert!(ru.contains("NEGATIVE STYLE RULES"));
        assert!(ru.contains("Science Style"));
        assert!(ru.contains("Вашти — она (сказала)"));
        let once = ru.clone();
        inject_ru_system_addendum(&mut ru, "Russian", "nonfiction science");
        assert_eq!(ru, once);
    }
}
