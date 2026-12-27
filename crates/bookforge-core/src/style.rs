//! Style sheets — per-book/series/global rendering hints injected into
//! the translation prompt.
//!
//! A style sheet captures the per-book stylistic decisions that
//! `--prompt-extra` was a thin proxy for: narrative register, dialogue
//! formality, loanword policy, and free-form custom instructions. Several
//! sheets at different scopes can be active simultaneously; they merge
//! `book > series > global` with the same precedence as glossary terms
//! (see [`merge_style_sheets`]).
//!
//! The merged sheet renders as a single prompt block; the prompt
//! template references it via `{{style_guide_block}}`. When no sheet is
//! active, the block renders to an empty string.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::glossary::GlossaryScopeKind;
use crate::language::is_russian_language;

/// Explicit book genre used to pick the RU instruction block, few-shot and
/// default sampling temperature instead of substring-matching free style text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BookGenre {
    Fiction,
    #[serde(alias = "sci-fi", alias = "scifi", alias = "science_fiction")]
    SciFi,
    Drama,
    Ya,
    BioMemoir,
    Nonfiction,
    Tech,
    Science,
    History,
    Health,
    Psych,
    Business,
    Finance,
    Journalism,
}

impl BookGenre {
    /// Exact parse of a canonical genre label or its common aliases.
    pub fn parse(raw: &str) -> Option<Self> {
        let g = raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        let genre = match g.as_str() {
            "fiction" | "novel" | "thriller" | "corporate_thriller" => Self::Fiction,
            "scifi" | "sci_fi" | "science_fiction" | "hard_scifi" | "hard_sci_fi" => Self::SciFi,
            "drama" | "drama_dialogue" => Self::Drama,
            "ya" | "young_adult" | "fiction_irony_ya" => Self::Ya,
            "bio_memoir" | "biography" | "memoir" | "bio" | "autobiography" => Self::BioMemoir,
            "nonfiction" | "non_fiction" | "general_nonfiction" => Self::Nonfiction,
            "tech" | "technology" => Self::Tech,
            "science" | "popular_science" => Self::Science,
            "history" | "historical" => Self::History,
            "health" | "medicine" | "medical" => Self::Health,
            "psych" | "psychology" => Self::Psych,
            "business" => Self::Business,
            "finance" | "economics" | "econ" | "markets" => Self::Finance,
            "journalism" | "reporting" | "news" => Self::Journalism,
            _ => return None,
        };
        Some(genre)
    }

    /// Best-effort classification of a legacy free-form style hint. Fiction
    /// markers win over domain words, so "hard science fiction" never falls
    /// into nonfiction just because it contains "science".
    pub fn from_hint(hint: &str) -> Option<Self> {
        let low = hint.to_ascii_lowercase();
        let tokens: Vec<&str> = low
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
            .collect();
        let has = |needle: &str| tokens.contains(&needle);
        let phrase = |needle: &str| low.contains(needle);
        if phrase("science fiction") || has("scifi") || phrase("sci-fi") {
            return Some(Self::SciFi);
        }
        if has("fiction") || has("novel") || has("thriller") || has("fantasy") || has("romance") {
            return Some(Self::Fiction);
        }
        if has("drama") {
            return Some(Self::Drama);
        }
        if has("ya") || phrase("young adult") {
            return Some(Self::Ya);
        }
        if has("biography") || has("memoir") || has("bio") || has("autobiography") {
            return Some(Self::BioMemoir);
        }
        if has("journalism") || has("reporting") || has("news") {
            return Some(Self::Journalism);
        }
        if has("finance") || has("economics") || has("econ") || has("markets") {
            return Some(Self::Finance);
        }
        if has("business") {
            return Some(Self::Business);
        }
        if has("psychology") || has("psych") {
            return Some(Self::Psych);
        }
        if has("health") || has("medicine") || has("medical") {
            return Some(Self::Health);
        }
        if has("history") || has("historical") {
            return Some(Self::History);
        }
        if has("science") {
            return Some(Self::Science);
        }
        if has("tech") || has("technology") {
            return Some(Self::Tech);
        }
        if has("nonfiction") || phrase("non-fiction") {
            return Some(Self::Nonfiction);
        }
        None
    }

    pub fn is_nonfiction(self) -> bool {
        !matches!(self, Self::Fiction | Self::SciFi | Self::Drama | Self::Ya)
    }

    /// Default draft-sampling temperature for Russian target profiles.
    pub fn ru_temperature(self) -> f32 {
        match self {
            Self::Fiction | Self::SciFi | Self::Drama | Self::Ya => 0.50,
            Self::BioMemoir => 0.40,
            Self::Nonfiction
            | Self::Tech
            | Self::Science
            | Self::History
            | Self::Health
            | Self::Psych
            | Self::Business
            | Self::Finance
            | Self::Journalism => 0.30,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fiction => "fiction",
            Self::SciFi => "sci_fi",
            Self::Drama => "drama",
            Self::Ya => "ya",
            Self::BioMemoir => "bio_memoir",
            Self::Nonfiction => "nonfiction",
            Self::Tech => "tech",
            Self::Science => "science",
            Self::History => "history",
            Self::Health => "health",
            Self::Psych => "psych",
            Self::Business => "business",
            Self::Finance => "finance",
            Self::Journalism => "journalism",
        }
    }
}

/// Narrative register: maps to source-language → target-language voice
/// conventions. Values are strings so the user can pick conventions
/// outside this enum (`passato_remoto` etc.) without us pre-enumerating
/// every target-language idiom.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterFields {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub narration: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub narration_tense: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialogue_default: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loanword_policy: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PossessorAdvice {
    Implicit,
    Distinct,
}

impl PossessorAdvice {
    pub fn hint(self) -> &'static str {
        match self {
            Self::Implicit => "В жесте можно опустить очевидное притяжательное. Сохрани контраст.",
            Self::Distinct => "Сохрани, чья это часть тела. Не приписывай её действующему лицу.",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceFields {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub possessor_blocks: std::collections::BTreeMap<String, PossessorAdvice>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub citation_blocks: std::collections::BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub narrator_register: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preserve_anglicisms: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_audience: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gender_of_unspecified_narrator: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoNotFields {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub translate_terms: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preserve_punctuation: Vec<String>,
}

/// One author wordplay/allusion card (`STYLE-05`): source token, kind, and a
/// single approved Russian adaptation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordplayAllusion {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ru_guidance: Option<String>,
}

/// Per-chapter / per-POV override for multi-narrator books (e.g. `LIGHT` vs `DARKNESS`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PovRule {
    pub chapter_pattern: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrator_gender: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tense: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address_to_reader: Option<String>,
    /// Pair narrator grammatical gender for dual narration (`"f+f"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair_gender: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rhythm_target: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbidden_register_words: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_register_tone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict_echo_guard: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub echo_exceptions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wordplay_and_allusions: Vec<WordplayAllusion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// Canonical glossary mapping with explicitly forbidden RU drifts/aliases.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForbiddenVariant {
    pub source: String,
    pub canonical: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub casing: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub banned_ru: Vec<String>,
}

/// Structured address register between two speakers/groups (`ты`/`вы`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TuVyRule {
    pub from: String,
    pub to: String,
    pub register: String,
    #[serde(default)]
    pub allow_switch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleSheet {
    pub scope_kind: GlossaryScopeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_id: Option<String>,
    pub target_language: String,
    #[serde(default)]
    pub register: RegisterFields,
    #[serde(default)]
    pub voice: VoiceFields,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_text_instructions: Option<String>,
    #[serde(default)]
    pub do_not: DoNotFields,
    /// Explicit Russian address matrix, e.g. `"Мария ↔ читатель: вы"`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tu_vy_pairs: Vec<String>,
    /// Structured speaker address rules (`from -> to: register`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tu_vy_matrix: Vec<TuVyRule>,
    /// Calques banned for this book.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub banned_calques: Vec<String>,
    /// Author-specific attack rhythm (arbitrary prose, per book, STYLE-05).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rhythm_target: Option<String>,
    /// Colloquialisms/register words banned for this book's narrator.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbidden_register_words: Vec<String>,
    /// One of `colloquial_ironic | austere_alien | essayistic |
    /// formal_corporate | high_literary`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_register_tone: Option<String>,
    /// Protect intentional echoes/refrains from the echo guard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict_echo_guard: Option<bool>,
    /// Intentional refrains/echoes exempt from the anti-echo guard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub echo_exceptions: Vec<String>,
    /// Key wordplay/allusions with one approved Russian adaptation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wordplay_and_allusions: Vec<WordplayAllusion>,
    /// Short recap of the previous chapter for scene continuity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter_recap: Option<String>,
    /// Explicit genre selected from the Book Bible or `--genre`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre: Option<BookGenre>,
    /// Russian `ё` policy: `keep`, `force`, or `strip`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yo_policy: Option<String>,
    /// Narrator grammatical gender for first-person past tense checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrator_gender: Option<String>,
    /// Chapter-pattern POV overrides (`chapter_pattern = "LIGHT|PROLOGUE"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pov_map: Vec<PovRule>,
    /// Policy for translating nonbinary `they/them` into grammatical Russian.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonbinary_strategy: Option<String>,
    /// Explicitly banned Russian aliases/drifts per source term.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbidden_variants: Vec<ForbiddenVariant>,
    /// Female surnames ending in a consonant that must not receive masculine inflections.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub indeclinable_female_names: Vec<String>,
}

fn token_boundary_matches(haystack: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(offset) = haystack[start..].find(needle) {
        let begin = start + offset;
        let end = begin + needle.len();
        let before_ok = haystack[..begin]
            .chars()
            .next_back()
            .is_none_or(|ch| !ch.is_alphanumeric());
        let after_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|ch| !ch.is_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        start = end;
    }
    false
}

/// Match a chapter title or href against `pov_map` (`|`-separated patterns,
/// case-insensitive) on token boundaries, preferring the most specific
/// (longest) matched pattern. `Chapter 1` never matches `Chapter 10` and
/// `LIGHT` never matches `FLIGHT`.
pub fn active_pov_for_chapter<'a>(
    sheet: &'a StyleSheet,
    section_label: &str,
) -> Option<&'a PovRule> {
    let label = section_label.trim().to_lowercase();
    if label.is_empty() {
        return None;
    }
    let mut best: Option<(usize, &'a PovRule)> = None;
    for rule in &sheet.pov_map {
        for pat in rule.chapter_pattern.split('|') {
            let pattern = pat.trim().to_lowercase();
            if pattern.is_empty() || !token_boundary_matches(&label, &pattern) {
                continue;
            }
            let specificity = pattern.chars().count();
            if best.is_none_or(|(best_specificity, _)| specificity > best_specificity) {
                best = Some((specificity, rule));
            }
        }
    }
    best.map(|(_, rule)| rule)
}

/// Effective narrator gender for a chapter, preferring `pov_map` over global `narrator_gender`.
pub fn effective_narrator_gender<'a>(
    sheet: &'a StyleSheet,
    section_label: &str,
) -> Option<&'a str> {
    if let Some(pov) = active_pov_for_chapter(sheet, section_label)
        && let Some(g) = pov.narrator_gender.as_deref()
    {
        return match g.trim().to_ascii_lowercase().as_str() {
            "" | "none" | "null" => None,
            _ => Some(g),
        };
    }
    sheet.narrator_gender.as_deref()
}

/// Pair narrator gender for a chapter (`pov_map[].pair_gender`, e.g. `"f+f"`).
pub fn effective_pair_gender<'a>(sheet: &'a StyleSheet, section_label: &str) -> Option<&'a str> {
    active_pov_for_chapter(sheet, section_label)
        .and_then(|pov| pov.pair_gender.as_deref())
        .map(str::trim)
        .filter(|g| !g.is_empty())
}

/// Active POV rhythm target, falling back to the sheet-level value.
pub fn effective_rhythm_target<'a>(sheet: &'a StyleSheet, section_label: &str) -> Option<&'a str> {
    active_pov_for_chapter(sheet, section_label)
        .and_then(|pov| pov.rhythm_target.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            sheet
                .rhythm_target
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
}

/// Active POV register tone preset, falling back to the sheet-level value.
pub fn effective_allowed_register_tone<'a>(
    sheet: &'a StyleSheet,
    section_label: &str,
) -> Option<&'a str> {
    active_pov_for_chapter(sheet, section_label)
        .and_then(|pov| pov.allowed_register_tone.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            sheet
                .allowed_register_tone
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
}

/// Active POV forbidden register words (POV override wins over sheet-level).
pub fn effective_forbidden_register_words<'a>(
    sheet: &'a StyleSheet,
    section_label: &str,
) -> &'a [String] {
    match active_pov_for_chapter(sheet, section_label) {
        Some(pov) if !pov.forbidden_register_words.is_empty() => &pov.forbidden_register_words,
        _ => &sheet.forbidden_register_words,
    }
}

/// Active POV strict echo guard flag (POV override wins over sheet-level).
pub fn effective_strict_echo_guard(sheet: &StyleSheet, section_label: &str) -> bool {
    active_pov_for_chapter(sheet, section_label)
        .and_then(|pov| pov.strict_echo_guard)
        .or(sheet.strict_echo_guard)
        .unwrap_or(false)
}

/// Active POV echo/refrain exceptions (POV override wins over sheet-level).
pub fn effective_echo_exceptions<'a>(sheet: &'a StyleSheet, section_label: &str) -> &'a [String] {
    match active_pov_for_chapter(sheet, section_label) {
        Some(pov) if !pov.echo_exceptions.is_empty() => &pov.echo_exceptions,
        _ => &sheet.echo_exceptions,
    }
}

/// Machine-derived source keys are matchers, never instructions for the model.
pub fn prompt_refrains(exceptions: &[String]) -> String {
    exceptions
        .iter()
        .map(String::as_str)
        .filter(|value| !value.trim_start().starts_with("en:"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Active POV wordplay/allusion cards (POV override wins over sheet-level).
pub fn effective_wordplay_and_allusions<'a>(
    sheet: &'a StyleSheet,
    section_label: &str,
) -> &'a [WordplayAllusion] {
    match active_pov_for_chapter(sheet, section_label) {
        Some(pov) if !pov.wordplay_and_allusions.is_empty() => &pov.wordplay_and_allusions,
        _ => &sheet.wordplay_and_allusions,
    }
}

/// Runtime sizing hints that accompany a built-in target-language style.
///
/// Some compact-vocabulary languages need substantially more output tokens
/// than their source text. Planning for that expansion before the first API
/// call avoids paying for predictable truncation-and-split retries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranslationSizingPolicy {
    pub max_segment_tokens: usize,
    pub batch_target_tokens: usize,
    pub batch_max_items: usize,
    pub output_token_multiplier: usize,
    pub min_output_tokens: u32,
    pub adaptive_sizing: bool,
}

/// Return target-specific planning hints for built-in linguistic styles.
/// Explicit CLI sizing options remain authoritative over these defaults.
pub fn built_in_sizing_policy_for_target(target_language: &str) -> Option<TranslationSizingPolicy> {
    if !target_language.trim().eq_ignore_ascii_case("Toki Pona") {
        return None;
    }

    Some(TranslationSizingPolicy {
        max_segment_tokens: 200,
        batch_target_tokens: 200,
        batch_max_items: 1,
        output_token_multiplier: 20,
        min_output_tokens: 4_096,
        adaptive_sizing: false,
    })
}

/// Return the built-in guidance for translation targets that need more than
/// the generic "translate naturally" prompt. Built-ins are deliberately
/// global and lowest-priority: stored and per-run style sheets are merged
/// after them and can refine every scalar field.
pub fn built_in_style_for_target(target_language: &str) -> Option<StyleSheet> {
    built_in_style_for_target_with_genre(target_language, None)
}

/// Built-in target profile with an optional explicit genre (from the Book
/// Bible or `--genre`). Genre is stored on the sheet, never inferred from
/// arbitrary style text by the prompt layer.
pub fn built_in_style_for_target_with_genre(
    target_language: &str,
    genre: Option<BookGenre>,
) -> Option<StyleSheet> {
    if is_russian_language(target_language) {
        let genre = genre.unwrap_or(BookGenre::Fiction);
        return Some(StyleSheet {
            scope_kind: GlossaryScopeKind::Global,
            scope_id: None,
            target_language: "Russian".to_string(),
            register: RegisterFields {
                narration: Some(
                    "живой литературный русский: ломай английский порядок слов, ставь рему в конец фразы, дроби громоздкие периоды на два предложения, сохраняя все факты и смыслы"
                        .to_string(),
                ),
                narration_tense: None,
                dialogue_default: Some(
                    "русская прямая речь: «— » в начале реплики, одна реплика — один абзац, пунктуация после слов автора — по правилам русского языка"
                        .to_string(),
                ),
                loanword_policy: Some(
                    "имена, топонимы и названия периодики — практическая транскрипция и склонение по Д. И. Ермоловичу; список do_not_translate из Book Bible соблюдай буквально"
                        .to_string(),
                ),
            },
            voice: VoiceFields {
                possessor_blocks: Default::default(),
                citation_blocks: Default::default(),
                narrator_register: Some(
                    "сохраняй голос автора, иронию, грубость и ритм; не смягчай и не канцеляризируй"
                        .to_string(),
                ),
                preserve_anglicisms: Some(false),
                target_audience: None,
                gender_of_unspecified_narrator: None,
            },
            free_text_instructions: Some(
                "Думай по-русски и пиши так, как сказал бы русский писатель. Глагол вместо отглагольного существительного и пассива. Начало фразы с «И», «Но», «А» допустимо ради ритма. Атрибуции диалога — естественные («сказал», «спросила»), без штампов. Не подавляй авторский повтор и анафору."
                    .to_string(),
            ),
            do_not: DoNotFields::default(),
            tu_vy_pairs: Vec::new(),
            tu_vy_matrix: Vec::new(),
            banned_calques: Vec::new(),
            rhythm_target: None,
            forbidden_register_words: Vec::new(),
            allowed_register_tone: None,
            strict_echo_guard: None,
            echo_exceptions: Vec::new(),
            wordplay_and_allusions: Vec::new(),
            chapter_recap: None,
            genre: Some(genre),
            yo_policy: None,
            narrator_gender: None,
            pov_map: Vec::new(),
            nonbinary_strategy: None,
            forbidden_variants: Vec::new(),
            indeclinable_female_names: Vec::new(),
        });
    }
    if !target_language.trim().eq_ignore_ascii_case("Toki Pona") {
        return None;
    }

    Some(StyleSheet {
        scope_kind: GlossaryScopeKind::Global,
        scope_id: None,
        target_language: "Toki Pona".to_string(),
        register: RegisterFields {
            narration: Some(
                "plain declarative toki pona in sitelen Lasina (Latin orthography), lowercase except proper names"
                    .to_string(),
            ),
            dialogue_default: Some(
                "direct speech introduced with 'li toki e ni:' or another grammatically complete speech clause"
                    .to_string(),
            ),
            loanword_policy: Some(
                "tokiponize proper names into capitalized modifiers following toki pona phonotactics; retain the original spelling at first mention when needed for identification"
                    .to_string(),
            ),
            ..RegisterFields::default()
        },
        voice: VoiceFields {
            narrator_register: Some(
                "neutral, concrete, and concise; prefer several short sentences over one overloaded sentence"
                    .to_string(),
            ),
            preserve_anglicisms: Some(false),
            ..VoiceFields::default()
        },
        free_text_instructions: Some(
            r#"Translate into Toki Pona, the minimalist constructed language.
- Use established Toki Pona vocabulary. Do not invent words to imitate the source language.
- Closed lowercase vocabulary (use no other lowercase words): a, akesi, ala, alasa, ale, ali, anpa, ante, anu, awen, e, en, epiku, esun, ijo, ike, ilo, insa, jaki, jan, jasima, jelo, jo, kala, kalama, kama, kasi, ken, kepeken, kijetesantakalu, kili, kin, kipisi, kiwen, ko, kokosila, kon, ku, kule, kulupu, kute, la, lanpan, lape, laso, lawa, leko, len, lete, li, lili, linja, linluwi, lipu, loje, lon, luka, lukin, lupa, ma, mama, mani, meli, meso, mi, mije, misikeke, moku, moli, monsi, monsuta, mu, mun, musi, mute, n, namako, nanpa, nasa, nasin, nena, ni, nimi, noka, o, oko, olin, ona, open, pake, pakala, pali, palisa, pan, pana, pi, pilin, pimeja, pini, pipi, poka, poki, pona, pu, sama, seli, selo, seme, sewi, sijelo, sike, sin, sina, sinpin, sitelen, soko, sona, soweli, suli, suno, supa, suwi, tan, taso, tawa, telo, tenpo, toki, tomo, tonsi, tu, unpa, uta, utala, walo, wan, waso, wawa, weka, wile.
- Follow Toki Pona grammar: modifiers follow their head; use li and e correctly; put prepositional phrases after the phrase they modify.
- Bare mi and sina subjects omit li: write "mi pona" and "sina sona", never "mi li pona" or "sina li sona". A modified subject may use li.
- en coordinates subjects only. Do not use en as a general translation of Italian "e"; repeat e for multiple objects, repeat li for multiple predicates, or split the sentence.
- pi regroups a following phrase of at least two words. Never translate Italian "di" mechanically as pi, and never write a one-word phrase such as "pi pona".
- Render proper names as capitalized tokiponized modifiers with a suitable head noun such as jan, ma, kulupu, or lipu. Keep names consistent throughout the book.
- Preserve every Arabic digit and protected Roman chapter numeral exactly. Do not spell exact numbers with repeated luka or mute; never repeat the same word three times in a row.
- Use ordinary Toki Pona plus the unchanged protected Roman numeral for chapter headings, for example lipu nanpa VI. Do not translate or calculate the numeral.
- Use only established Toki Pona words and capitalized proper names. Circumlocute technical concepts with core vocabulary; never invent lowercase words such as milijon, nukiliya, atomi, molekule, or bioteknoloji.
- Translate every source-language prose fragment, even when it begins or ends mid-sentence because of a page break. Never copy Italian prose through as a fallback.
- Put whitespace after sentence-ending punctuation; never fuse the end of one sentence to the next word.
- Dense abstract prose cannot be mapped word for word. Preserve every claim and logical relation by restating it concretely, splitting long source sentences into multiple short sentences when necessary.
- Preserve the author's position, tone, emphasis, and rhetorical intent. Do not soften, endorse, rebut, summarize, omit, or add commentary.
- Preserve every inline marker, protected span, and footnote reference exactly as required by the output contract."#
                .to_string(),
        ),
        do_not: DoNotFields::default(),
        tu_vy_pairs: Vec::new(),
        tu_vy_matrix: Vec::new(),
        banned_calques: Vec::new(),
        rhythm_target: None,
        forbidden_register_words: Vec::new(),
        allowed_register_tone: None,
        strict_echo_guard: None,
        echo_exceptions: Vec::new(),
        wordplay_and_allusions: Vec::new(),
        chapter_recap: None,
        genre: None,
        yo_policy: None,
        narrator_gender: None,
        pov_map: Vec::new(),
        nonbinary_strategy: None,
        forbidden_variants: Vec::new(),
        indeclinable_female_names: Vec::new(),
    })
}

/// Merge multiple style sheets following `book > series > global`
/// precedence (mirrors [`crate::glossary::merge_scope_terms`]). For
/// scalar Optional fields, the highest-priority non-`None` wins. For
/// `do_not.translate_terms` and `do_not.preserve_punctuation`, vectors
/// concatenate with deduplication. `free_text_instructions` concatenates
/// global-first → book-last so book-level instructions appear most
/// prominently to the model. Returns `None` if no input sheets carry any
/// content.
pub fn merge_style_sheets(sheets: &[StyleSheet]) -> Option<StyleSheet> {
    if sheets.is_empty() {
        return None;
    }
    let target_language = sheets[0].target_language.clone();
    let mut ordered: Vec<&StyleSheet> = sheets.iter().collect();
    ordered.sort_by_key(|sheet| sheet.scope_kind.priority());

    let mut merged = StyleSheet {
        scope_kind: GlossaryScopeKind::Global,
        scope_id: None,
        target_language,
        register: RegisterFields::default(),
        voice: VoiceFields::default(),
        free_text_instructions: None,
        do_not: DoNotFields::default(),
        tu_vy_pairs: Vec::new(),
        tu_vy_matrix: Vec::new(),
        banned_calques: Vec::new(),
        rhythm_target: None,
        forbidden_register_words: Vec::new(),
        allowed_register_tone: None,
        strict_echo_guard: None,
        echo_exceptions: Vec::new(),
        wordplay_and_allusions: Vec::new(),
        chapter_recap: None,
        genre: None,
        yo_policy: None,
        narrator_gender: None,
        pov_map: Vec::new(),
        nonbinary_strategy: None,
        forbidden_variants: Vec::new(),
        indeclinable_female_names: Vec::new(),
    };
    let mut instructions: Vec<String> = Vec::new();
    let mut tu_vy_seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut banned_seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut forbidden_register_seen: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    let mut echo_exception_seen: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    let mut wordplay_seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut translate_seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut punct_seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

    for sheet in ordered {
        if let Some(value) = sheet.register.narration.as_ref() {
            merged.register.narration = Some(value.clone());
        }
        if let Some(value) = sheet.register.narration_tense.as_ref() {
            merged.register.narration_tense = Some(value.clone());
        }
        if let Some(value) = sheet.register.dialogue_default.as_ref() {
            merged.register.dialogue_default = Some(value.clone());
        }
        if let Some(value) = sheet.register.loanword_policy.as_ref() {
            merged.register.loanword_policy = Some(value.clone());
        }
        if let Some(value) = sheet.voice.narrator_register.as_ref() {
            merged.voice.narrator_register = Some(value.clone());
        }
        merged
            .voice
            .citation_blocks
            .extend(sheet.voice.citation_blocks.iter().cloned());
        merged
            .voice
            .possessor_blocks
            .extend(sheet.voice.possessor_blocks.clone());
        if let Some(value) = sheet.voice.preserve_anglicisms {
            merged.voice.preserve_anglicisms = Some(value);
        }
        if let Some(value) = sheet.voice.target_audience.as_ref() {
            merged.voice.target_audience = Some(value.clone());
        }
        if let Some(value) = sheet.voice.gender_of_unspecified_narrator.as_ref() {
            merged.voice.gender_of_unspecified_narrator = Some(value.clone());
        }
        if let Some(value) = sheet
            .free_text_instructions
            .as_ref()
            .filter(|s| !s.trim().is_empty())
        {
            instructions.push(value.trim().to_string());
        }
        for term in &sheet.do_not.translate_terms {
            if translate_seen.insert(term.clone()) {
                merged.do_not.translate_terms.push(term.clone());
            }
        }
        for token in &sheet.do_not.preserve_punctuation {
            if punct_seen.insert(token.clone()) {
                merged.do_not.preserve_punctuation.push(token.clone());
            }
        }
        if let Some(value) = sheet.chapter_recap.as_ref() {
            merged.chapter_recap = Some(value.clone());
        }
        if let Some(value) = sheet.genre {
            merged.genre = Some(value);
        }
        if let Some(value) = sheet.yo_policy.as_ref() {
            merged.yo_policy = Some(value.clone());
        }
        if let Some(value) = sheet.narrator_gender.as_ref() {
            merged.narrator_gender = Some(value.clone());
        }
        for pair in &sheet.tu_vy_pairs {
            if tu_vy_seen.insert(pair.clone()) {
                merged.tu_vy_pairs.push(pair.clone());
            }
        }
        for calque in &sheet.banned_calques {
            if banned_seen.insert(calque.clone()) {
                merged.banned_calques.push(calque.clone());
            }
        }
        if let Some(value) = sheet
            .rhythm_target
            .as_ref()
            .filter(|s| !s.trim().is_empty())
        {
            merged.rhythm_target = Some(value.trim().to_string());
        }
        if let Some(value) = sheet
            .allowed_register_tone
            .as_ref()
            .filter(|s| !s.trim().is_empty())
        {
            merged.allowed_register_tone = Some(value.trim().to_string());
        }
        if let Some(value) = sheet.strict_echo_guard {
            merged.strict_echo_guard = Some(value);
        }
        for word in &sheet.forbidden_register_words {
            if !word.trim().is_empty() && forbidden_register_seen.insert(word.clone()) {
                merged.forbidden_register_words.push(word.clone());
            }
        }
        for word in &sheet.echo_exceptions {
            if !word.trim().is_empty() && echo_exception_seen.insert(word.clone()) {
                merged.echo_exceptions.push(word.clone());
            }
        }
        for card in &sheet.wordplay_and_allusions {
            if !card.source.trim().is_empty() && wordplay_seen.insert(card.source.to_lowercase()) {
                merged.wordplay_and_allusions.push(card.clone());
            }
        }
        if !sheet.pov_map.is_empty() {
            merged.pov_map = sheet.pov_map.clone();
        }
        if let Some(value) = sheet.nonbinary_strategy.as_ref() {
            merged.nonbinary_strategy = Some(value.clone());
        }
        if !sheet.forbidden_variants.is_empty() {
            merged.forbidden_variants = sheet.forbidden_variants.clone();
        }
        if !sheet.tu_vy_matrix.is_empty() {
            merged.tu_vy_matrix = sheet.tu_vy_matrix.clone();
        }
        for name in &sheet.indeclinable_female_names {
            if !merged
                .indeclinable_female_names
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(name))
            {
                merged.indeclinable_female_names.push(name.clone());
            }
        }
    }
    if !instructions.is_empty() {
        merged.free_text_instructions = Some(instructions.join("\n\n"));
    }
    if has_content(&merged) {
        Some(merged)
    } else {
        None
    }
}

fn has_content(s: &StyleSheet) -> bool {
    let RegisterFields {
        narration,
        narration_tense,
        dialogue_default,
        loanword_policy,
    } = &s.register;
    let VoiceFields {
        possessor_blocks: _,
        citation_blocks: _,
        narrator_register,
        preserve_anglicisms,
        target_audience,
        gender_of_unspecified_narrator,
    } = &s.voice;
    narration.is_some()
        || narration_tense.is_some()
        || dialogue_default.is_some()
        || loanword_policy.is_some()
        || narrator_register.is_some()
        || preserve_anglicisms.is_some()
        || target_audience.is_some()
        || gender_of_unspecified_narrator.is_some()
        || s.free_text_instructions.is_some()
        || !s.do_not.translate_terms.is_empty()
        || !s.do_not.preserve_punctuation.is_empty()
        || !s.tu_vy_pairs.is_empty()
        || !s.banned_calques.is_empty()
        || s.rhythm_target.is_some()
        || !s.forbidden_register_words.is_empty()
        || s.allowed_register_tone.is_some()
        || s.strict_echo_guard.is_some()
        || !s.echo_exceptions.is_empty()
        || !s.wordplay_and_allusions.is_empty()
        || s.chapter_recap.is_some()
        || s.genre.is_some()
        || s.yo_policy.is_some()
        || s.narrator_gender.is_some()
        || !s.pov_map.is_empty()
        || s.nonbinary_strategy.is_some()
        || !s.forbidden_variants.is_empty()
        || !s.tu_vy_matrix.is_empty()
        || !s.indeclinable_female_names.is_empty()
}

/// Render the merged style sheet as a prompt block. Empty input returns
/// an empty string so the placeholder substitutes to nothing in
/// templates that don't reference style guides.
pub fn render_style_block(merged: Option<&StyleSheet>) -> String {
    let Some(sheet) = merged else {
        return String::new();
    };
    let mut out = String::from("=== Active style guide ===\n");
    if let Some(genre) = sheet.genre {
        out.push_str(&format!("Genre: {}.\n", genre.as_str()));
    }
    if let Some(narration) = &sheet.register.narration {
        let mut line = format!("Register: {narration}");
        if let Some(tense) = &sheet.register.narration_tense {
            line.push_str(&format!(", narration in {tense}"));
        }
        out.push_str(&line);
        out.push_str(".\n");
    } else if let Some(tense) = &sheet.register.narration_tense {
        out.push_str(&format!("Narration tense: {tense}.\n"));
    }
    if let Some(dialogue) = &sheet.register.dialogue_default {
        out.push_str(&format!("Dialogue default: {dialogue}.\n"));
    }
    if let Some(policy) = &sheet.register.loanword_policy {
        out.push_str(&format!("Loanword policy: {policy}.\n"));
    }
    if let Some(voice) = &sheet.voice.narrator_register {
        out.push_str(&format!("Narrator voice: {voice}.\n"));
    }
    if let Some(audience) = &sheet.voice.target_audience {
        out.push_str(&format!("Target audience: {audience}.\n"));
    }
    if let Some(gender) = &sheet.voice.gender_of_unspecified_narrator {
        out.push_str(&format!("Unspecified-narrator gender: {gender}.\n"));
    }
    if let Some(preserve) = sheet.voice.preserve_anglicisms {
        out.push_str(&format!("Preserve anglicisms: {preserve}.\n"));
    }
    if !sheet.tu_vy_pairs.is_empty() {
        out.push_str(&format!(
            "Address pairs (ты/вы): {}.\n",
            sheet.tu_vy_pairs.join("; ")
        ));
    }
    if !sheet.banned_calques.is_empty() {
        out.push_str(&format!(
            "Banned calques: {}.\n",
            sheet.banned_calques.join("; ")
        ));
    }
    if let Some(tone) = sheet.allowed_register_tone.as_deref() {
        out.push_str(&format!("Allowed register tone: {tone}.\n"));
    }
    if let Some(rhythm) = sheet.rhythm_target.as_deref() {
        out.push_str(&format!("Rhythm target: {rhythm}.\n"));
    }
    if !sheet.forbidden_register_words.is_empty() {
        out.push_str(&format!(
            "Forbidden register words: {}.\n",
            sheet.forbidden_register_words.join(", ")
        ));
    }
    if sheet.strict_echo_guard == Some(true) {
        let mut line = "Strict echo guard: on".to_string();
        let visible = prompt_refrains(&sheet.echo_exceptions);
        if !visible.is_empty() {
            line.push_str(&format!("; intentional refrains kept: {visible}"));
        }
        out.push_str(&line);
        out.push_str(".\n");
    }
    if !sheet.wordplay_and_allusions.is_empty() {
        let cards: Vec<String> = sheet
            .wordplay_and_allusions
            .iter()
            .map(format_wordplay_card)
            .collect();
        out.push_str(&format!("Wordplay and allusions: {}.\n", cards.join("; ")));
    }
    if let Some(recap) = &sheet.chapter_recap {
        out.push_str(&format!("Chapter recap: {recap}.\n"));
    }
    if let Some(policy) = &sheet.yo_policy {
        out.push_str(&format!("Ё policy: {policy}.\n"));
    }
    if let Some(gender) = &sheet.narrator_gender {
        let is_ru = sheet.target_language.eq_ignore_ascii_case("ru")
            || sheet.target_language.eq_ignore_ascii_case("russian");
        if is_ru {
            match gender.trim().to_ascii_lowercase().as_str() {
                "f" | "she" | "fem" | "female" | "ж" | "женский" => out.push_str(
                    "Narrator gender: f (рассказчик — ЖЕНЩИНА: строго пиши «я видела / я ждала / я сказала / я пошла / я поняла», НЕ «я видел / я ждал»!).\n",
                ),
                "m" | "he" | "masc" | "male" | "м" | "мужской" => out.push_str(
                    "Narrator gender: m (рассказчик — МУЖЧИНА: строго пиши «я видел / я ждал / я сказал / я пошёл / я понял», НЕ «я видела / я ждала»!).\n",
                ),
                "they" | "plural" | "nb" | "nonbinary" => out.push_str(
                    "Narrator gender: they (рассказчик — множественное число / небинарно: избегай ед. ч. рода в прошедшем времени!).\n",
                ),
                _ => out.push_str(&format!("Narrator gender: {gender}.\n")),
            }
        } else {
            out.push_str(&format!("Narrator gender: {gender}.\n"));
        }
    }
    if !sheet.do_not.preserve_punctuation.is_empty() {
        out.push_str(&format!(
            "Preserve punctuation: {}.\n",
            sheet.do_not.preserve_punctuation.join(" ")
        ));
    }
    if !sheet.do_not.translate_terms.is_empty() {
        out.push_str(&format!(
            "Do not translate: {}.\n",
            sheet.do_not.translate_terms.join(", ")
        ));
    }
    if !sheet.pov_map.is_empty() {
        out.push_str("POV map (chapter pattern → narrator gender / tense / reader address):\n");
        for pov in &sheet.pov_map {
            let mut bits = Vec::new();
            if let Some(n) = pov.narrator.as_deref() {
                bits.push(n.to_string());
            }
            if let Some(g) = pov.narrator_gender.as_deref() {
                bits.push(format!("gender={g}"));
            }
            if let Some(t) = pov.tense.as_deref() {
                bits.push(format!("tense={t}"));
            }
            if let Some(a) = pov.address_to_reader.as_deref() {
                bits.push(format!("reader={a}"));
            }
            if let Some(pair) = pov.pair_gender.as_deref() {
                bits.push(format!("pair={pair}"));
            }
            if let Some(tone) = pov.allowed_register_tone.as_deref() {
                bits.push(format!("tone={tone}"));
            }
            if let Some(rhythm) = pov.rhythm_target.as_deref() {
                bits.push(format!("rhythm={rhythm}"));
            }
            if !pov.forbidden_register_words.is_empty() {
                bits.push(format!(
                    "forbidden={}",
                    pov.forbidden_register_words.join(", ")
                ));
            }
            if !pov.wordplay_and_allusions.is_empty() {
                let cards: Vec<String> = pov
                    .wordplay_and_allusions
                    .iter()
                    .map(format_wordplay_card)
                    .collect();
                bits.push(format!("wordplay={}", cards.join("; ")));
            }
            out.push_str(&format!(
                "- [{}]: {}\n",
                pov.chapter_pattern,
                bits.join(", ")
            ));
        }
    }
    if let Some(nb) = sheet.nonbinary_strategy.as_deref() {
        out.push_str(&format!("Nonbinary strategy: {nb}.\n"));
    }
    if !sheet.forbidden_variants.is_empty() {
        let items: Vec<String> = sheet
            .forbidden_variants
            .iter()
            .map(|v| {
                format!(
                    "{} → {} (запрещено: {})",
                    v.source,
                    v.canonical,
                    v.banned_ru.join(", ")
                )
            })
            .collect();
        out.push_str(&format!("Forbidden term drifts: {}.\n", items.join("; ")));
    }
    if !sheet.indeclinable_female_names.is_empty() {
        out.push_str(&format!(
            "Indeclinable female names (НЕ склонять!): {}.\n",
            sheet.indeclinable_female_names.join(", ")
        ));
    }
    if !sheet.tu_vy_matrix.is_empty() {
        let items: Vec<String> = sheet
            .tu_vy_matrix
            .iter()
            .map(|r| {
                let sw = if r.allow_switch { " (switch ok)" } else { "" };
                format!("{} → {}: {}{sw}", r.from, r.to, r.register)
            })
            .collect();
        out.push_str(&format!("Address matrix: {}.\n", items.join("; ")));
    }
    if let Some(instructions) = sheet
        .free_text_instructions
        .as_ref()
        .filter(|s| !s.trim().is_empty())
    {
        out.push_str("\nCustom instructions:\n");
        out.push_str(instructions.trim());
        out.push('\n');
    }
    out.push_str("=== End style guide ===\n");
    out
}

fn format_wordplay_card(card: &WordplayAllusion) -> String {
    let source = card.source.trim();
    let kind = card
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|k| format!(" ({k})"))
        .unwrap_or_default();
    let guidance = card
        .ru_guidance
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|g| format!(" → {g}"))
        .unwrap_or_default();
    format!("[{source}{kind}]{guidance}")
}

/// Stable fingerprint of the merged style sheet for cache namespacing
/// and snapshot integrity. When `merged` is `None`, returns the
/// fingerprint of the empty payload — stable across runs and across
/// upgrades, so users without `--style` see no cache invalidation.
pub fn style_fingerprint(merged: Option<&StyleSheet>) -> String {
    let payload = serde_json::json!({
        "schema": 1,
        "merged": merged,
    });
    let serialized = serde_json::to_vec(&payload).unwrap_or_default();
    let digest = Sha256::digest(serialized);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        write!(&mut hex, "{byte:02x}").expect("write to string");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(scope: GlossaryScopeKind, target: &str) -> StyleSheet {
        StyleSheet {
            scope_kind: scope,
            scope_id: Some("test".to_string()),
            target_language: target.to_string(),
            register: RegisterFields::default(),
            voice: VoiceFields::default(),
            free_text_instructions: None,
            do_not: DoNotFields::default(),
            tu_vy_pairs: Vec::new(),
            tu_vy_matrix: Vec::new(),
            banned_calques: Vec::new(),
            rhythm_target: None,
            forbidden_register_words: Vec::new(),
            allowed_register_tone: None,
            strict_echo_guard: None,
            echo_exceptions: Vec::new(),
            wordplay_and_allusions: Vec::new(),
            chapter_recap: None,
            genre: None,
            yo_policy: None,
            narrator_gender: None,
            pov_map: Vec::new(),
            nonbinary_strategy: None,
            forbidden_variants: Vec::new(),
            indeclinable_female_names: Vec::new(),
        }
    }

    #[test]
    fn merge_returns_none_for_empty_input() {
        assert!(merge_style_sheets(&[]).is_none());
    }

    #[test]
    fn toki_pona_has_built_in_translation_guidance() {
        let sheet = built_in_style_for_target("  toki pona  ").expect("built-in style");
        let sizing =
            built_in_sizing_policy_for_target("  toki pona  ").expect("built-in sizing policy");
        let rendered = render_style_block(Some(&sheet));
        assert_eq!(sheet.target_language, "Toki Pona");
        assert!(rendered.contains("Toki Pona grammar"));
        assert!(rendered.contains("Do not soften, endorse, rebut"));
        assert_eq!(sizing.max_segment_tokens, 200);
        assert_eq!(sizing.batch_target_tokens, 200);
        assert_eq!(sizing.batch_max_items, 1);
        assert_eq!(sizing.output_token_multiplier, 20);
        assert_eq!(sizing.min_output_tokens, 4_096);
        assert!(!sizing.adaptive_sizing);
        assert!(built_in_style_for_target("Italian").is_none());
        assert!(built_in_sizing_policy_for_target("Italian").is_none());
    }

    #[test]
    fn merge_returns_none_when_all_sheets_are_empty() {
        let sheets = vec![sheet(GlossaryScopeKind::Global, "Italian")];
        assert!(merge_style_sheets(&sheets).is_none());
    }

    #[test]
    fn merge_applies_book_over_series_over_global_precedence_for_scalars() {
        let mut global = sheet(GlossaryScopeKind::Global, "Italian");
        global.register.narration = Some("neutral".to_string());
        global.register.dialogue_default = Some("Lei".to_string());
        let mut series = sheet(GlossaryScopeKind::Series, "Italian");
        series.register.narration = Some("literary".to_string());
        let mut book = sheet(GlossaryScopeKind::Book, "Italian");
        book.register.dialogue_default = Some("tu".to_string());

        let merged = merge_style_sheets(&[global, series, book]).expect("merged");
        assert_eq!(merged.register.narration.as_deref(), Some("literary"));
        assert_eq!(merged.register.dialogue_default.as_deref(), Some("tu"));
    }

    #[test]
    fn merge_concatenates_free_text_global_first_book_last() {
        let mut global = sheet(GlossaryScopeKind::Global, "Italian");
        global.free_text_instructions = Some("global hint".to_string());
        let mut book = sheet(GlossaryScopeKind::Book, "Italian");
        book.free_text_instructions = Some("book hint".to_string());

        let merged = merge_style_sheets(&[book, global]).expect("merged");
        let text = merged.free_text_instructions.expect("instructions");
        let g = text.find("global hint").expect("global");
        let b = text.find("book hint").expect("book");
        assert!(g < b, "global instructions render before book-level ones");
    }

    #[test]
    fn merge_dedupes_do_not_translate_terms() {
        let mut global = sheet(GlossaryScopeKind::Global, "Italian");
        global.do_not.translate_terms = vec!["mithril".to_string()];
        let mut book = sheet(GlossaryScopeKind::Book, "Italian");
        book.do_not.translate_terms = vec!["mithril".to_string(), "lembas".to_string()];
        let merged = merge_style_sheets(&[global, book]).expect("merged");
        assert_eq!(merged.do_not.translate_terms.len(), 2);
        assert!(
            merged
                .do_not
                .translate_terms
                .contains(&"mithril".to_string())
        );
        assert!(
            merged
                .do_not
                .translate_terms
                .contains(&"lembas".to_string())
        );
    }

    #[test]
    fn render_block_returns_empty_when_no_sheet() {
        assert_eq!(render_style_block(None), "");
    }

    #[test]
    fn render_block_skips_unset_fields() {
        let mut s = sheet(GlossaryScopeKind::Book, "Italian");
        s.register.dialogue_default = Some("tu".to_string());
        let rendered = render_style_block(Some(&s));
        assert!(rendered.contains("Dialogue default: tu."));
        assert!(!rendered.contains("Register:"));
        assert!(!rendered.contains("Narrator voice:"));
    }

    #[test]
    fn render_block_includes_free_text_instructions_after_structured_fields() {
        let mut s = sheet(GlossaryScopeKind::Book, "Italian");
        s.register.narration = Some("literary".to_string());
        s.free_text_instructions = Some("Maintain a literary register.".to_string());
        let rendered = render_style_block(Some(&s));
        let reg = rendered.find("Register:").expect("register present");
        let instr = rendered
            .find("Maintain a literary register.")
            .expect("instructions present");
        assert!(reg < instr);
    }

    #[test]
    fn style_fingerprint_is_stable_across_field_order() {
        let mut a = sheet(GlossaryScopeKind::Book, "Italian");
        a.register.narration = Some("literary".to_string());
        a.register.dialogue_default = Some("tu".to_string());
        let mut b = sheet(GlossaryScopeKind::Book, "Italian");
        b.register.dialogue_default = Some("tu".to_string());
        b.register.narration = Some("literary".to_string());
        assert_eq!(style_fingerprint(Some(&a)), style_fingerprint(Some(&b)));
    }

    #[test]
    fn style_fingerprint_of_none_is_stable() {
        let f1 = style_fingerprint(None);
        let f2 = style_fingerprint(None);
        assert_eq!(f1, f2);
        assert_ne!(f1, "");
    }

    #[test]
    fn legacy_style_sheet_json_deserializes_with_defaults_for_new_fields() {
        let legacy = serde_json::json!({
            "scope_kind": "book",
            "scope_id": "book_a",
            "target_language": "Russian",
            "register": {"dialogue_default": "вы"},
            "voice": {},
            "do_not": {}
        });
        let sheet: StyleSheet = serde_json::from_value(legacy).expect("legacy sheet parses");
        assert!(sheet.tu_vy_pairs.is_empty());
        assert!(sheet.banned_calques.is_empty());
        assert!(sheet.chapter_recap.is_none());
        assert!(sheet.genre.is_none());
        assert!(sheet.yo_policy.is_none());
        assert!(sheet.narrator_gender.is_none());
    }

    #[test]
    fn russian_style_sheet_round_trips_new_fields() {
        let mut sheet = sheet(GlossaryScopeKind::Book, "Russian");
        sheet.tu_vy_pairs = vec!["Мария ↔ читатель: вы".to_string()];
        sheet.banned_calques = vec!["делать разницу".to_string()];
        sheet.chapter_recap = Some("Героиня уехала в Париж".to_string());
        sheet.genre = Some(BookGenre::BioMemoir);
        sheet.yo_policy = Some("keep".to_string());
        sheet.narrator_gender = Some("f".to_string());
        let json = serde_json::to_string(&sheet).unwrap();
        let restored: StyleSheet = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, sheet);
        let rendered = render_style_block(Some(&restored));
        assert!(rendered.contains("Address pairs (ты/вы): Мария ↔ читатель: вы."));
        assert!(rendered.contains("Banned calques: делать разницу."));
        assert!(rendered.contains("Chapter recap: Героиня уехала в Париж."));
        assert!(rendered.contains("Genre: bio_memoir."));
        assert!(rendered.contains("Ё policy: keep."));
        assert!(rendered.contains("Narrator gender: f (рассказчик — ЖЕНЩИНА:"));
        assert!(rendered.contains("я ждала"));
    }

    #[test]
    fn russian_built_in_profile_selects_explicit_genre() {
        let fiction = built_in_style_for_target_with_genre("ru", Some(BookGenre::Nonfiction))
            .expect("ru built-in");
        assert_eq!(fiction.genre, Some(BookGenre::Nonfiction));
        assert_eq!(fiction.target_language, "Russian");
        assert!(built_in_style_for_target("Russian").is_some());
        assert!(built_in_style_for_target("Italian").is_none());
    }

    #[test]
    fn genre_parse_table_classifies_fiction_vs_nonfiction() {
        assert_eq!(BookGenre::parse("hard sci-fi"), Some(BookGenre::SciFi));
        assert_eq!(
            BookGenre::parse("corporate thriller"),
            Some(BookGenre::Fiction)
        );
        assert!(!BookGenre::parse("hard sci-fi").unwrap().is_nonfiction());
        assert!(
            !BookGenre::parse("corporate thriller")
                .unwrap()
                .is_nonfiction()
        );
        for (label, expected) in [
            ("history", BookGenre::History),
            ("health", BookGenre::Health),
            ("psych", BookGenre::Psych),
            ("econ", BookGenre::Finance),
        ] {
            let parsed = BookGenre::parse(label).expect(label);
            assert_eq!(parsed, expected, "{label}");
            assert!(parsed.is_nonfiction(), "{label}");
        }
    }

    #[test]
    fn legacy_hint_classifier_does_not_turn_science_fiction_into_nonfiction() {
        assert!(
            !BookGenre::from_hint("hard science fiction")
                .unwrap()
                .is_nonfiction()
        );
        assert!(
            !BookGenre::from_hint("corporate thriller")
                .unwrap()
                .is_nonfiction()
        );
        assert!(BookGenre::from_hint("history").unwrap().is_nonfiction());
        assert!(
            BookGenre::from_hint("health psychology")
                .unwrap()
                .is_nonfiction()
        );
    }

    #[test]
    fn active_pov_matches_token_boundaries_and_prefers_most_specific() {
        let mut book = sheet(GlossaryScopeKind::Book, "Russian");
        book.pov_map = vec![
            PovRule {
                chapter_pattern: "Chapter 1".to_string(),
                narrator: Some("first".to_string()),
                ..Default::default()
            },
            PovRule {
                chapter_pattern: "Chapter 10".to_string(),
                narrator: Some("tenth".to_string()),
                ..Default::default()
            },
        ];
        assert_eq!(
            active_pov_for_chapter(&book, "Chapter 10 ch10.xhtml")
                .and_then(|pov| pov.narrator.as_deref()),
            Some("tenth")
        );
        assert_eq!(
            active_pov_for_chapter(&book, "Chapter 1 ch01.xhtml")
                .and_then(|pov| pov.narrator.as_deref()),
            Some("first")
        );
        assert!(
            active_pov_for_chapter(&book, "Chapter 100 ch100.xhtml").is_none(),
            "Chapter 1 must not match inside Chapter 100"
        );

        book.pov_map = vec![
            PovRule {
                chapter_pattern: "LIGHT".to_string(),
                narrator: Some("light".to_string()),
                ..Default::default()
            },
            PovRule {
                chapter_pattern: "1.1 LIGHT".to_string(),
                narrator: Some("specific".to_string()),
                ..Default::default()
            },
        ];
        assert_eq!(
            active_pov_for_chapter(&book, "FLIGHT f2.xhtml")
                .and_then(|pov| pov.narrator.as_deref()),
            None,
            "LIGHT must not match inside FLIGHT"
        );
        assert_eq!(
            active_pov_for_chapter(&book, "1.1 LIGHT l1.xhtml")
                .and_then(|pov| pov.narrator.as_deref()),
            Some("specific"),
            "the most specific (longest) pattern wins"
        );

        book.pov_map = vec![
            PovRule {
                chapter_pattern: "AB".to_string(),
                narrator: Some("first-tie".to_string()),
                ..Default::default()
            },
            PovRule {
                chapter_pattern: "CD".to_string(),
                narrator: Some("second-tie".to_string()),
                ..Default::default()
            },
        ];
        assert_eq!(
            active_pov_for_chapter(&book, "AB CD")
                .and_then(|pov| pov.narrator.as_deref()),
            Some("first-tie"),
            "equal specificity keeps rule order"
        );
    }

    #[test]
    fn style_05_pov_voice_fields_merge_render_and_effective_helpers() {
        let mut book = sheet(GlossaryScopeKind::Book, "Russian");
        book.rhythm_target = Some("короткие рубленые фразы".to_string());
        book.forbidden_register_words = vec!["короче".to_string()];
        book.allowed_register_tone = Some("austere_alien".to_string());
        book.strict_echo_guard = Some(true);
        book.echo_exceptions = vec!["Пелена".to_string()];
        book.wordplay_and_allusions = vec![WordplayAllusion {
            source: "cut corners".to_string(),
            kind: Some("idiom".to_string()),
            ru_guidance: Some("срезать углы".to_string()),
        }];
        book.pov_map = vec![PovRule {
            chapter_pattern: "DARKNESS".to_string(),
            narrator: Some("Отдел".to_string()),
            narrator_gender: Some("they".to_string()),
            pair_gender: Some("f+f".to_string()),
            rhythm_target: Some("длинные периоды".to_string()),
            forbidden_register_words: vec!["фигня".to_string()],
            allowed_register_tone: Some("high_literary".to_string()),
            strict_echo_guard: Some(true),
            echo_exceptions: vec!["Общий контур".to_string()],
            wordplay_and_allusions: vec![WordplayAllusion {
                source: "living-ness".to_string(),
                kind: Some("coinage".to_string()),
                ru_guidance: Some("живом-ность".to_string()),
            }],
            ..Default::default()
        }];
        let merged = merge_style_sheets(&[book]).expect("merged");
        let label = "2.4 DARKNESS";
        assert_eq!(
            effective_allowed_register_tone(&merged, label),
            Some("high_literary")
        );
        assert_eq!(
            effective_rhythm_target(&merged, label),
            Some("длинные периоды")
        );
        assert_eq!(effective_pair_gender(&merged, label), Some("f+f"));
        assert_eq!(
            effective_forbidden_register_words(&merged, label),
            &["фигня".to_string()]
        );
        assert!(effective_strict_echo_guard(&merged, label));
        assert_eq!(
            effective_echo_exceptions(&merged, label),
            &["Общий контур".to_string()]
        );
        assert_eq!(
            effective_wordplay_and_allusions(&merged, label)[0]
                .source
                .as_str(),
            "living-ness"
        );
        let rendered = render_style_block(Some(&merged));
        assert!(rendered.contains("Allowed register tone: austere_alien"));
        assert!(rendered.contains("Rhythm target: короткие рубленые фразы"));
        assert!(rendered.contains("Forbidden register words: короче"));
        assert!(rendered.contains("Wordplay and allusions: [cut corners (idiom)] → срезать углы"));
        assert!(rendered.contains("pair=f+f"));
        assert!(rendered.contains("tone=high_literary"));
        assert!(rendered.contains("wordplay=[living-ness (coinage)] → живом-ность"));
    }
}
