mod dialogue;

use std::collections::{HashMap, HashSet};

use bookforge_core::{
    entity::EntityGender,
    glossary::{
        GlossaryCandidate, GlossaryCategory, GlossaryScopeKind, extract_glossary_candidates,
    },
    ir::{Block, BlockKind, Book},
    language::is_russian_language,
    segment::estimate_tokens,
    style::{
        BookGenre, DoNotFields, ForbiddenVariant, PovRule, RegisterFields, StyleSheet, TuVyRule,
        VoiceFields,
    },
};
use serde::{Deserialize, Serialize};

use crate::{
    AttemptPhase, CompletionRequest, LlmError, LlmProvider, PromptLibrary, RequestMetadata,
    ResponseFormat, Substitutions, provider::TokenUsage,
};

const DEFAULT_BIBLE_DIGEST_BUDGET_TOKENS: usize = 14_000;
const MIN_BIBLE_DIGEST_BUDGET_TOKENS: usize = 4_000;
const DEFAULT_BIBLE_MAX_OUTPUT_TOKENS: u32 = 8_192;
const DEFAULT_REASONING_BIBLE_MAX_OUTPUT_TOKENS: u32 = 16_384;
const SCENE_EVIDENCE_BUDGET_TOKENS: usize = 900;

/// Configuration for the 1-call Pre-Translation Book Bible generator.
#[derive(Debug, Clone)]
pub struct BookBibleConfig {
    pub source_language: Option<String>,
    pub target_language: String,
    pub provider: String,
    pub model: String,
    pub max_entities: usize,
    pub max_glossary_terms: usize,
    pub digest_budget_tokens: usize,
    pub max_output_tokens: Option<u32>,
}

impl BookBibleConfig {
    pub fn new(
        source_language: Option<String>,
        target_language: impl Into<String>,
        provider: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            source_language,
            target_language: target_language.into(),
            provider: provider.into(),
            model: model.into(),
            max_entities: 50,
            max_glossary_terms: 60,
            digest_budget_tokens: DEFAULT_BIBLE_DIGEST_BUDGET_TOKENS,
            max_output_tokens: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookBibleEntity {
    pub source_name: String,
    pub target_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gender_target: Option<EntityGender>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookBibleGlossaryTerm {
    pub source_text: String,
    pub target_text: String,
    #[serde(default = "default_glossary_category")]
    pub category: GlossaryCategory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default)]
    pub case_sensitive: bool,
}

fn default_glossary_category() -> GlossaryCategory {
    GlossaryCategory::Other
}

pub use bookforge_core::style::WordplayAllusion;

/// Allowed stylistic register presets (`allowed_register_tone`, STYLE-05).
pub const ALLOWED_REGISTER_TONES: &[&str] = &[
    "colloquial_ironic",
    "austere_alien",
    "essayistic",
    "formal_corporate",
    "high_literary",
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookBibleStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narration: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narration_tense: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialogue_default: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loanword_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrator_register: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preserve_anglicisms: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_audience: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gender_of_unspecified_narrator: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub do_not_translate: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preserve_punctuation: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_text_instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre: Option<BookGenre>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tu_vy_pairs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub banned_calques: Vec<String>,
    /// STYLE-05: author-specific attack rhythm (arbitrary prose, per book).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rhythm_target: Option<String>,
    /// STYLE-05: colloquialisms/register words banned for this book's narrator.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbidden_register_words: Vec<String>,
    /// STYLE-05: one of `colloquial_ironic | austere_alien | essayistic |
    /// formal_corporate | high_literary`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_register_tone: Option<String>,
    /// STYLE-05: protect intentional echoes/refrains from the echo guard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict_echo_guard: Option<bool>,
    /// Intentional refrains/echoes exempt from the anti-echo guard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub echo_exceptions: Vec<String>,
    /// STYLE-05: key wordplay/allusions with a single approved RU adaptation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wordplay_and_allusions: Vec<WordplayAllusion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter_recap: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yo_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrator_gender: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pov_map: Vec<PovRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonbinary_strategy: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbidden_variants: Vec<ForbiddenVariant>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tu_vy_matrix: Vec<TuVyRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub indeclinable_female_names: Vec<String>,
}

impl BookBibleStyle {
    pub fn is_empty(&self) -> bool {
        self.narration.is_none()
            && self.narration_tense.is_none()
            && self.dialogue_default.is_none()
            && self.loanword_policy.is_none()
            && self.narrator_register.is_none()
            && self.preserve_anglicisms.is_none()
            && self.target_audience.is_none()
            && self.gender_of_unspecified_narrator.is_none()
            && self.do_not_translate.is_empty()
            && self.preserve_punctuation.is_empty()
            && self.free_text_instructions.is_none()
            && self.genre.is_none()
            && self.tu_vy_pairs.is_empty()
            && self.banned_calques.is_empty()
            && self.rhythm_target.is_none()
            && self.forbidden_register_words.is_empty()
            && self.allowed_register_tone.is_none()
            && self.strict_echo_guard.is_none()
            && self.echo_exceptions.is_empty()
            && self.wordplay_and_allusions.is_empty()
            && self.chapter_recap.is_none()
            && self.yo_policy.is_none()
            && self.narrator_gender.is_none()
            && self.pov_map.is_empty()
            && self.nonbinary_strategy.is_none()
            && self.forbidden_variants.is_empty()
            && self.tu_vy_matrix.is_empty()
            && self.indeclinable_female_names.is_empty()
    }

    pub fn to_style_sheet(
        &self,
        scope_kind: GlossaryScopeKind,
        scope_id: Option<String>,
        target_language: &str,
    ) -> StyleSheet {
        StyleSheet {
            scope_kind,
            scope_id: if scope_kind == GlossaryScopeKind::Global {
                None
            } else {
                scope_id
            },
            target_language: target_language.to_string(),
            register: RegisterFields {
                narration: clean_opt(self.narration.clone()),
                narration_tense: clean_opt(self.narration_tense.clone()),
                dialogue_default: clean_opt(self.dialogue_default.clone()),
                loanword_policy: clean_opt(self.loanword_policy.clone()),
            },
            voice: VoiceFields {
                possessor_blocks: Default::default(),
                citation_blocks: Default::default(),
                narrator_register: clean_opt(self.narrator_register.clone()),
                preserve_anglicisms: self.preserve_anglicisms,
                target_audience: clean_opt(self.target_audience.clone()),
                gender_of_unspecified_narrator: clean_opt(
                    self.gender_of_unspecified_narrator.clone(),
                ),
            },
            free_text_instructions: compose_bible_free_text(self),
            do_not: DoNotFields {
                translate_terms: clean_vec(&self.do_not_translate),
                preserve_punctuation: clean_vec(&self.preserve_punctuation),
            },
            tu_vy_pairs: clean_vec(&self.tu_vy_pairs),
            banned_calques: clean_vec(&self.banned_calques),
            rhythm_target: clean_opt(self.rhythm_target.clone()),
            forbidden_register_words: clean_vec(&self.forbidden_register_words),
            allowed_register_tone: clean_opt(self.allowed_register_tone.clone()),
            strict_echo_guard: self.strict_echo_guard,
            echo_exceptions: clean_vec(&self.echo_exceptions),
            wordplay_and_allusions: normalize_wordplay(self.wordplay_and_allusions.clone()),
            chapter_recap: clean_opt(self.chapter_recap.clone()),
            genre: self.genre,
            yo_policy: clean_opt(self.yo_policy.clone()).map(|p| p.to_lowercase()),
            narrator_gender: clean_opt(self.narrator_gender.clone())
                .or_else(|| clean_opt(self.gender_of_unspecified_narrator.clone()))
                .and_then(|g| {
                    bookforge_core::entity::normalize_gender(&g).map(|g| g.as_short().to_string())
                }),
            pov_map: self.pov_map.clone(),
            nonbinary_strategy: clean_opt(self.nonbinary_strategy.clone()),
            forbidden_variants: self.forbidden_variants.clone(),
            tu_vy_matrix: self.tu_vy_matrix.clone(),
            indeclinable_female_names: clean_vec(&self.indeclinable_female_names),
        }
    }
}

/// STYLE-05: render the universal `VOICE` line + author-specific guard rails
/// from the Book Bible data only (no hardcoded book names in Rust).
/// `rhythm_target`, `forbidden_register_words`, `allowed_register_tone`,
/// `strict_echo_guard`, `echo_exceptions`, `wordplay_and_allusions` are all
/// author-supplied per-book values.
pub fn render_voice_card(style: &BookBibleStyle) -> Option<String> {
    let tone = style
        .allowed_register_tone
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let register = style
        .narrator_register
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut parts = Vec::new();
    if let Some(tone) = tone {
        parts.push(format!("ТОН: {tone}"));
    }
    if let Some(register) = register {
        parts.push(format!("РЕГИСТР: {register}"));
    }
    if let Some(rhythm) = style
        .rhythm_target
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("РИТМ: {rhythm}"));
    }
    let forbidden: Vec<String> = style
        .forbidden_register_words
        .iter()
        .chain(style.banned_calques.iter())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !forbidden.is_empty() {
        parts.push(format!("ЗАПРЕЩЕНО: {}", forbidden.join(", ")));
    }
    if style.strict_echo_guard == Some(true) {
        let mut echo = "ПОВТОРЫ: держи strict echo guard (без однокоренных стыков)".to_string();
        if !style.echo_exceptions.is_empty() {
            echo.push_str("; намеренные рефрены сохраняй: ");
            echo.push_str(&style.echo_exceptions.join(", "));
        }
        parts.push(echo);
    }
    if !style.wordplay_and_allusions.is_empty() {
        let cards: Vec<String> = style
            .wordplay_and_allusions
            .iter()
            .filter(|w| !w.source.trim().is_empty())
            .map(|w| {
                let source = w.source.trim();
                let kind = w
                    .kind
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|k| format!(" ({k})"))
                    .unwrap_or_default();
                let guidance = w
                    .ru_guidance
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|g| format!(" → {g}"))
                    .unwrap_or_default();
                format!("[{source}{kind}]{guidance}")
            })
            .collect();
        if !cards.is_empty() {
            parts.push(format!("КАЛАМБУРЫ И АЛЛЮЗИИ: {}", cards.join("; ")));
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!("[АВТОРСКИЙ ГОЛОС] VOICE: {}", parts.join("; ")))
}

fn compose_bible_free_text(style: &BookBibleStyle) -> Option<String> {
    let base = clean_opt(style.free_text_instructions.clone());
    let voice = render_voice_card(style);
    match (base, voice) {
        (Some(base), Some(voice)) => Some(format!("{base}\n{voice}")),
        (None, Some(voice)) => Some(voice),
        (base, None) => base,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookBibleProposal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub entities: Vec<BookBibleEntity>,
    #[serde(default)]
    pub glossary_terms: Vec<BookBibleGlossaryTerm>,
    #[serde(default)]
    pub style: BookBibleStyle,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BookBibleReport {
    pub proposal: BookBibleProposal,
    pub detected_candidates: usize,
    pub sampled_chapters: usize,
    pub input_tokens: u64,
    pub input_cached_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug, Deserialize)]
struct RawBibleResponse {
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    entities: Vec<RawBibleEntity>,
    #[serde(default)]
    glossary_terms: Vec<RawBibleGlossaryTerm>,
    #[serde(default)]
    style: RawBibleStyle,
}

#[derive(Debug, Deserialize)]
struct RawBibleEntity {
    #[serde(default)]
    source_name: String,
    #[serde(default)]
    target_name: String,
    #[serde(default)]
    gender_target: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    notes: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawBibleGlossaryTerm {
    #[serde(default)]
    source_text: String,
    #[serde(default)]
    target_text: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    case_sensitive: bool,
}

#[derive(Debug, Default, Deserialize)]
struct RawBibleStyle {
    #[serde(default)]
    narration: Option<String>,
    #[serde(default)]
    narration_tense: Option<String>,
    #[serde(default)]
    dialogue_default: Option<String>,
    #[serde(default)]
    loanword_policy: Option<String>,
    #[serde(default)]
    narrator_register: Option<String>,
    #[serde(default)]
    preserve_anglicisms: Option<bool>,
    #[serde(default)]
    target_audience: Option<String>,
    #[serde(default)]
    gender_of_unspecified_narrator: Option<String>,
    #[serde(default)]
    do_not_translate: Vec<String>,
    #[serde(default)]
    preserve_punctuation: Vec<String>,
    #[serde(default)]
    free_text_instructions: Option<String>,
    #[serde(default)]
    genre: Option<String>,
    #[serde(default)]
    tu_vy_pairs: Vec<String>,
    #[serde(default)]
    banned_calques: Vec<String>,
    #[serde(default)]
    rhythm_target: Option<String>,
    #[serde(default)]
    forbidden_register_words: Vec<String>,
    #[serde(default)]
    allowed_register_tone: Option<String>,
    #[serde(default)]
    strict_echo_guard: Option<bool>,
    #[serde(default)]
    echo_exceptions: Vec<String>,
    #[serde(default)]
    wordplay_and_allusions: Vec<WordplayAllusion>,
    #[serde(default)]
    chapter_recap: Option<String>,
    #[serde(default)]
    yo_policy: Option<String>,
    #[serde(default)]
    narrator_gender: Option<String>,
    #[serde(default)]
    pov_map: Vec<PovRule>,
    #[serde(default)]
    nonbinary_strategy: Option<String>,
    #[serde(default)]
    forbidden_variants: Vec<ForbiddenVariant>,
    #[serde(default)]
    tu_vy_matrix: Vec<TuVyRule>,
    #[serde(default)]
    indeclinable_female_names: Vec<String>,
}

/// Generate a pre-translation Book Bible (entities, conceptual glossary, and
/// style/typography sheet) in a single structured LLM call fed by EPUB
/// metadata, chapter outline, deterministically mined proper nouns/terms, and
/// 4-6 representative chapter excerpts.
pub async fn generate_book_bible<P>(
    provider: P,
    book: &Book,
    config: &BookBibleConfig,
) -> Result<BookBibleReport, LlmError>
where
    P: LlmProvider,
{
    let library = PromptLibrary::global();
    let source_lang = config
        .source_language
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            book.metadata
                .language
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("auto");

    let max_output_tokens = config.max_output_tokens.unwrap_or_else(|| {
        if provider.is_reasoning() {
            DEFAULT_REASONING_BIBLE_MAX_OUTPUT_TOKENS
        } else {
            DEFAULT_BIBLE_MAX_OUTPUT_TOKENS
        }
    });

    let mut effective_budget = config
        .digest_budget_tokens
        .max(MIN_BIBLE_DIGEST_BUDGET_TOKENS);

    let (response, detected_candidates, sampled_chapters) = loop {
        let (digest, detected_candidates, sampled_chapters) = digest_for_target(
            book,
            source_lang,
            effective_budget,
            is_russian_language(&config.target_language),
        );

        let mut vars = Substitutions::new();
        vars.string("source_language", source_lang)
            .string("target_language", &config.target_language)
            .number("max_entities", config.max_entities.max(1))
            .number("max_glossary_terms", config.max_glossary_terms.max(1))
            .raw("book_digest", &digest);

        let template = if is_russian_language(&config.target_language) {
            &library.book_bible_ru
        } else {
            &library.book_bible
        };
        let rendered = template
            .render(&vars)
            .map_err(|err| LlmError::InvalidResponse(err.to_string()))?;
        let mut system = rendered.system;
        crate::ru_prompts::inject_ru_system_addendum(&mut system, &config.target_language, "");

        match provider
            .complete(CompletionRequest {
                system,
                user: rendered.user,
                response_format: ResponseFormat::Json,
                temperature: 0.15,
                max_output_tokens: Some(max_output_tokens),
                metadata: RequestMetadata {
                    provider: Some(config.provider.clone()),
                    model: Some(config.model.clone()),
                    segment_id: Some("book_bible".to_string()),
                    batch_id: Some("book_bible".to_string()),
                    segment_ids: Vec::new(),
                    phase: Some(AttemptPhase::Primary),
                    block_ids: Vec::new(),
                    prompt_template: Some(template.name.clone()),
                    prompt_version: Some(template.version.clone()),
                    ..RequestMetadata::default()
                },
            })
            .await
        {
            Ok(resp) => break (resp, detected_candidates, sampled_chapters),
            Err(err)
                if is_context_limit_error(&err)
                    && effective_budget > MIN_BIBLE_DIGEST_BUDGET_TOKENS =>
            {
                effective_budget = (effective_budget / 2).max(MIN_BIBLE_DIGEST_BUDGET_TOKENS);
            }
            Err(err) => return Err(err),
        }
    };

    let usage = TokenUsage::from(&response);
    let parsed: RawBibleResponse = parse_json_response(&response.content)?;
    let proposal = normalize_proposal(parsed, config.max_entities, config.max_glossary_terms);

    Ok(BookBibleReport {
        proposal,
        detected_candidates,
        sampled_chapters,
        input_tokens: usage.input.unwrap_or(0),
        input_cached_tokens: usage.cached_input.unwrap_or(0),
        output_tokens: usage.output.unwrap_or(0),
    })
}

const EVIDENCE_STOP_WORDS: &[&str] = &[
    "about",
    "after",
    "again",
    "against",
    "almost",
    "along",
    "already",
    "although",
    "always",
    "another",
    "anything",
    "around",
    "asked",
    "away",
    "back",
    "because",
    "became",
    "become",
    "before",
    "began",
    "begin",
    "behind",
    "being",
    "below",
    "between",
    "both",
    "came",
    "cannot",
    "could",
    "didn't",
    "does",
    "doesn't",
    "doing",
    "done",
    "down",
    "during",
    "each",
    "either",
    "else",
    "enough",
    "even",
    "ever",
    "every",
    "everything",
    "felt",
    "few",
    "first",
    "five",
    "four",
    "from",
    "gave",
    "going",
    "gone",
    "good",
    "got",
    "great",
    "had",
    "has",
    "have",
    "having",
    "herself",
    "himself",
    "his",
    "how",
    "however",
    "into",
    "itself",
    "just",
    "knew",
    "know",
    "known",
    "large",
    "last",
    "later",
    "least",
    "left",
    "less",
    "like",
    "little",
    "long",
    "looked",
    "made",
    "make",
    "many",
    "maybe",
    "might",
    "more",
    "most",
    "much",
    "must",
    "myself",
    "never",
    "next",
    "nothing",
    "often",
    "once",
    "only",
    "other",
    "others",
    "ought",
    "ourselves",
    "over",
    "own",
    "perhaps",
    "place",
    "put",
    "quite",
    "rather",
    "really",
    "replied",
    "right",
    "said",
    "same",
    "saw",
    "say",
    "says",
    "seemed",
    "seen",
    "self",
    "shall",
    "she",
    "should",
    "since",
    "small",
    "some",
    "someone",
    "something",
    "sometimes",
    "soon",
    "started",
    "still",
    "such",
    "take",
    "taken",
    "tell",
    "than",
    "that",
    "their",
    "theirs",
    "them",
    "themselves",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "things",
    "think",
    "this",
    "those",
    "though",
    "thought",
    "three",
    "through",
    "told",
    "took",
    "toward",
    "towards",
    "turned",
    "under",
    "until",
    "upon",
    "used",
    "very",
    "want",
    "wanted",
    "was",
    "way",
    "well",
    "went",
    "were",
    "what",
    "when",
    "where",
    "whether",
    "which",
    "while",
    "who",
    "whom",
    "whose",
    "why",
    "will",
    "with",
    "within",
    "without",
    "would",
    "young",
];

fn evidence_words(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '’' || c == '-'))
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|w| w.chars().count() >= 3)
        .collect()
}

fn evidence_stem(word: &str) -> String {
    let w = word.to_lowercase();
    for suffix in ["ing", "ed", "es", "s"] {
        if w.len() > suffix.len() + 3 && w.ends_with(suffix) {
            return w[..w.len() - suffix.len()].to_string();
        }
    }
    w
}

fn evidence_term_key(term: &str) -> String {
    let words: Vec<&str> = term.split_whitespace().collect();
    if words.len() == 1 {
        evidence_stem(words[0])
    } else {
        term.to_lowercase()
    }
}

fn is_short_evidence_term(term: &str) -> bool {
    let words: Vec<&str> = term.split_whitespace().collect();
    !words.is_empty()
        && words.len() <= 3
        && term.chars().filter(|c| c.is_alphabetic()).count() >= 3
        && term
            .chars()
            .all(|c| c.is_alphanumeric() || c.is_whitespace() || matches!(c, '-' | '\'' | '’'))
}

/// Extract short quoted terms and re-asks (`«X?»`, `«X»?`, `— X?`, `*X*`).
fn extract_evidence_terms(text: &str) -> (Vec<String>, Vec<String>) {
    let mut reasks = Vec::new();
    let mut quoted = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let (_, ch) = chars[i];
        let close = match ch {
            '«' => Some('»'),
            '“' => Some('”'),
            '‘' => Some('’'),
            '"' => Some('"'),
            _ => None,
        };
        if let Some(close) = close {
            let mut j = i + 1;
            while j < chars.len() && chars[j].1 != close {
                j += 1;
            }
            if j < chars.len() {
                let inner: String = chars[i + 1..j].iter().map(|(_, c)| *c).collect();
                let trimmed = inner.trim();
                let ends_q = trimmed.ends_with('?');
                let followed_q = chars.get(j + 1).is_some_and(|(_, c)| *c == '?');
                let term = trimmed.trim_end_matches('?').trim();
                if is_short_evidence_term(term) {
                    if ends_q || followed_q {
                        reasks.push(term.to_string());
                    } else {
                        quoted.push(term.to_string());
                    }
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    // Markdown-style italics (`*term*` / `_term_`).
    for delim in ['*', '_'] {
        let mut rest = text;
        while let Some(start) = rest.find(delim) {
            let after = &rest[start + delim.len_utf8()..];
            let Some(end) = after.find(delim) else {
                break;
            };
            let inner = after[..end].trim();
            if is_short_evidence_term(inner) {
                quoted.push(inner.to_string());
            }
            rest = &after[end + delim.len_utf8()..];
        }
    }
    // Short dash-led question replicas (`— Buffing?`).
    for line in text.lines() {
        let trimmed = line.trim();
        let body = trimmed
            .strip_prefix('—')
            .or_else(|| trimmed.strip_prefix("- "))
            .map(str::trim);
        if let Some(body) = body
            && body.ends_with('?')
        {
            let term = body.trim_end_matches('?').trim();
            if is_short_evidence_term(term) && term.split_whitespace().count() <= 2 {
                reasks.push(term.to_string());
            }
        }
    }
    (reasks, quoted)
}

fn evidence_snippet(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(90).collect()
}

#[derive(Debug, Default)]
struct EvidenceTerm {
    reasks: Vec<(usize, String)>,
    quoted: Vec<(usize, String)>,
    sections: HashSet<usize>,
    count: usize,
    first: Option<(usize, String)>,
    last: Option<(usize, String)>,
}

/// L01: deterministic, fixed-budget evidence collector. Groups short re-asks,
/// quoted/italic terms, and atypical terms recurring across chapters so a
/// re-ask and its late reference land in one digest entry.
pub fn collect_scene_evidence_digest(book: &Book, budget_tokens: usize) -> String {
    scene_evidence_except(book, budget_tokens, &HashSet::new())
}

fn scene_evidence_except(book: &Book, budget_tokens: usize, covered: &HashSet<String>) -> String {
    if budget_tokens == 0 {
        return String::new();
    }
    let blocks_by_id: HashMap<&str, &Block> =
        book.blocks.iter().map(|b| (b.id.0.as_str(), b)).collect();
    let mut terms: HashMap<String, EvidenceTerm> = HashMap::new();
    let ensure = |key: String, terms: &mut HashMap<String, EvidenceTerm>| {
        terms.entry(key.clone()).or_default();
        key
    };

    for (sec_idx, section) in book.sections.iter().enumerate() {
        let section_no = sec_idx + 1;
        for bid in &section.block_ids {
            let Some(block) = blocks_by_id.get(bid.0.as_str()).copied() else {
                continue;
            };
            if matches!(block.kind, BlockKind::PageFurniture | BlockKind::Code) {
                continue;
            }
            let text = block_plain_text(block);
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let snippet = evidence_snippet(trimmed);
            let (reasks, quoted) = extract_evidence_terms(trimmed);
            for term in reasks {
                let key = ensure(evidence_term_key(&term), &mut terms);
                if let Some(entry) = terms.get_mut(&key) {
                    entry.reasks.push((section_no, snippet.clone()));
                }
            }
            for term in quoted {
                let key = ensure(evidence_term_key(&term), &mut terms);
                if let Some(entry) = terms.get_mut(&key) {
                    entry.quoted.push((section_no, snippet.clone()));
                }
            }
            for word in evidence_words(trimmed) {
                if word.chars().count() < 5
                    || is_bible_stop_word(&word)
                    || EVIDENCE_STOP_WORDS.contains(&word.as_str())
                {
                    continue;
                }
                let key = ensure(evidence_stem(&word), &mut terms);
                if let Some(entry) = terms.get_mut(&key) {
                    entry.sections.insert(section_no);
                    entry.count += 1;
                    if entry.first.is_none() {
                        entry.first = Some((section_no, snippet.clone()));
                    }
                    entry.last = Some((section_no, snippet.clone()));
                }
            }
        }
    }

    let mut ranked: Vec<(String, EvidenceTerm)> = terms
        .into_iter()
        .filter(|(key, _)| !covered.contains(key))
        .filter(|(_, entry)| {
            !entry.reasks.is_empty()
                || !entry.quoted.is_empty()
                || (entry.sections.len() >= 2 && entry.count <= 12)
        })
        .collect();
    ranked.sort_by(|(ka, a), (kb, b)| {
        let a_signal = (!a.reasks.is_empty(), !a.quoted.is_empty(), a.sections.len());
        let b_signal = (!b.reasks.is_empty(), !b.quoted.is_empty(), b.sections.len());
        b_signal
            .cmp(&a_signal)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| ka.cmp(kb))
    });

    let mut out = String::new();
    for (key, entry) in ranked.into_iter().take(16) {
        let mut parts: Vec<String> = Vec::new();
        if let Some((sec, snip)) = entry.reasks.first() {
            parts.push(format!("re-ask: \"{snip}\" (s{sec})"));
        }
        if let Some((sec, snip)) = entry.quoted.first() {
            parts.push(format!("quoted: \"{snip}\" (s{sec})"));
        }
        if let Some((sec, snip)) = entry.first.as_ref()
            && entry.sections.len() >= 2
        {
            parts.push(format!("first: \"{snip}\" (s{sec})"));
        }
        if let Some((sec, snip)) = entry.last.as_ref()
            && entry.sections.len() >= 2
            && entry
                .first
                .as_ref()
                .is_none_or(|(first_sec, _)| first_sec != sec)
        {
            parts.push(format!("late: \"{snip}\" (s{sec})"));
        }
        if parts.is_empty() {
            continue;
        }
        let line = format!("- {key} | {}\n", parts.join(" | "));
        if estimate_tokens(&out) + estimate_tokens(&line) > budget_tokens {
            break;
        }
        out.push_str(&line);
    }
    out
}

/// Build the deterministic pre-flight source digest: metadata, chapter outline,
/// mined recurring proper nouns/concepts, and 4-6 representative chapter
/// samples bounded to `budget_tokens`.
pub fn build_book_bible_digest(
    book: &Book,
    source_language: &str,
    budget_tokens: usize,
) -> (String, usize, usize) {
    digest_for_target(book, source_language, budget_tokens, false)
}

fn digest_for_target(
    book: &Book,
    source_language: &str,
    budget_tokens: usize,
    russian: bool,
) -> (String, usize, usize) {
    let mut out = String::new();
    let title = book
        .metadata
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Untitled book");
    out.push_str("=== Book Metadata ===\n");
    out.push_str(&format!("Title: {title}\n"));
    if !book.metadata.creators.is_empty() {
        out.push_str(&format!("Authors: {}\n", book.metadata.creators.join(", ")));
    }
    if let Some(lang) = book
        .metadata
        .language
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        out.push_str(&format!("Metadata language: {lang}\n"));
    }

    let translatable_blocks: Vec<Block> = book
        .blocks
        .iter()
        .filter(|b| !matches!(b.kind, BlockKind::PageFurniture | BlockKind::Code))
        .cloned()
        .collect();
    let blocks_by_id: HashMap<&str, &Block> =
        book.blocks.iter().map(|b| (b.id.0.as_str(), b)).collect();
    let total_tokens: usize = translatable_blocks
        .iter()
        .map(|b| estimate_tokens(block_plain_text(b).trim()))
        .sum();
    out.push_str(&format!(
        "Sections: {} | Blocks: {} | Est. source tokens: {}\n\n",
        book.sections.len(),
        translatable_blocks.len(),
        total_tokens
    ));

    // Chapter / section outline (capped at 45 rows so huge anthologies stay compact).
    out.push_str("=== Chapter Outline ===\n");
    for (idx, section) in book.sections.iter().take(45).enumerate() {
        let heading = section
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(section.id.0.as_str());
        let non_empty = section
            .block_ids
            .iter()
            .filter_map(|id| blocks_by_id.get(id.0.as_str()).copied())
            .filter(|b| {
                !matches!(b.kind, BlockKind::PageFurniture | BlockKind::Code)
                    && !block_plain_text(b).trim().is_empty()
            })
            .count();
        out.push_str(&format!(
            "{}. {} ({} blocks)\n",
            idx + 1,
            heading,
            non_empty
        ));
    }
    if book.sections.len() > 45 {
        out.push_str(&format!(
            "... (+{} more sections)\n",
            book.sections.len() - 45
        ));
    }
    out.push('\n');

    // Deterministic glossary/entity candidate mining (W2-07): 140 raw
    // candidates, then prioritized so names/surnames from ALL chapters and
    // capitalized faction/department terms (>= 3 occurrences) survive the
    // digest budget and yield 25-45 real terms for a novel.
    let raw_candidates =
        extract_glossary_candidates(&translatable_blocks, source_language, 2, Some(140));
    let candidates = prioritize_glossary_candidates(raw_candidates, &translatable_blocks, 140);
    let detected_candidates = candidates.len();
    if !candidates.is_empty() {
        out.push_str("=== Deterministically Mined Recurring Names & Terms ===\n");
        for cand in &candidates {
            out.push_str(&format!(
                "- {} [{}] ({}x)\n",
                cand.source_text,
                cand.category.as_str(),
                cand.source_count
            ));
        }
        out.push('\n');
    }

    // STYLE-07: deterministic pre-flight idiom/allusion/neologism radar using
    // the shared `bookforge_ru_qa::idiom_allusion_radar` scanner (no duplicated
    // implementation in this crate).
    if let Some(report) = crate::idiom_radar::scan_radar_from_blocks(&translatable_blocks) {
        let radar = crate::idiom_radar::global_digest(&report, 2_400);
        if !radar.trim().is_empty() {
            out.push_str("=== Pre-flight Idiom, Allusion & Neologism Radar ===\n");
            out.push_str(&radar);
            out.push_str("\n\n");
        }
    }

    // L01: lightweight deterministic scene-evidence digest (re-asks, quoted
    // terms, recurring atypical terms across chapters) with a fixed budget.
    // Select 4-6 stratified substantive sections spanning the book.
    let substantive_indices: Vec<usize> = book
        .sections
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.block_ids
                .iter()
                .filter_map(|id| blocks_by_id.get(id.0.as_str()).copied())
                .filter(|b| !matches!(b.kind, BlockKind::PageFurniture | BlockKind::Code))
                .map(|b| block_plain_text(b).trim().len())
                .sum::<usize>()
                >= 80
        })
        .map(|(i, _)| i)
        .collect();
    let sample_indices = if substantive_indices.is_empty() {
        (0..book.sections.len().min(6)).collect::<Vec<_>>()
    } else {
        pick_stratified_indices(&substantive_indices, 6)
    };
    let sampled_chapters = sample_indices.len();

    let spare = budget_tokens.saturating_sub(estimate_tokens(&out) + 400 * sampled_chapters.max(3));
    let allowance = spare.min(SCENE_EVIDENCE_BUDGET_TOKENS);
    let mut covered = HashSet::new();
    let linked = if russian {
        dialogue::callback_evidence(&translatable_blocks, allowance.min(256), &mut covered)
    } else {
        String::new()
    };
    let evidence = scene_evidence_except(
        book,
        allowance.saturating_sub(estimate_tokens(&linked)),
        &covered,
    );
    if !linked.is_empty() || !evidence.trim().is_empty() {
        out.push_str("=== Scene Evidence Digest (re-asks, quotes, recurring terms) ===\n");
        out.push_str(&linked);
        out.push_str(&evidence);
        out.push_str("\n\n");
    }
    let header_tokens = estimate_tokens(&out);
    let remaining_budget = budget_tokens.saturating_sub(header_tokens).max(1_000);
    let per_section_budget = remaining_budget
        .checked_div(sampled_chapters)
        .map_or(remaining_budget, |v| v.max(400));

    out.push_str("=== Representative Chapter Excerpts ===\n");
    for sec_idx in sample_indices {
        let section = &book.sections[sec_idx];
        let heading = section
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(section.id.0.as_str());
        out.push_str(&format!("\n--- Section {}: {} ---\n", sec_idx + 1, heading));
        let mut used = 0usize;
        for bid in &section.block_ids {
            let Some(block) = blocks_by_id.get(bid.0.as_str()).copied() else {
                continue;
            };
            if matches!(block.kind, BlockKind::PageFurniture | BlockKind::Code) {
                continue;
            }
            let text = block_plain_text(block);
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let t = estimate_tokens(trimmed).max(1);
            if used > 0 && used + t > per_section_budget {
                out.push_str("[... excerpt truncated ...]\n");
                break;
            }
            out.push_str(trimmed);
            out.push_str("\n\n");
            used += t;
        }
    }

    (out, detected_candidates, sampled_chapters)
}

/// W2-07: rank mined candidates for the Book Bible digest. Proper names,
/// multi-word capitalized terms (factions/departments/ships) and terms with
/// `>= 3` occurrences get priority; single common capitalized words sink.
fn prioritize_glossary_candidates(
    candidates: Vec<GlossaryCandidate>,
    blocks: &[Block],
    limit: usize,
) -> Vec<GlossaryCandidate> {
    let mut by_key: HashMap<String, GlossaryCandidate> = candidates
        .into_iter()
        .map(|c| (c.source_text.to_lowercase(), c))
        .collect();

    // Supplement with capitalized multi-word / single terms from ALL chapters
    // that occur >= 3 times, so late-chapter factions/departments are not
    // lost when the raw extractor truncates by raw frequency.
    let mut counts: HashMap<String, (usize, String)> = HashMap::new();
    for block in blocks {
        let text = block_plain_text(block);
        let words: Vec<&str> = text
            .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '’' || c == '\''))
            .filter(|w| w.chars().any(|c| c.is_alphabetic()))
            .collect();
        let mut idx = 0usize;
        while idx < words.len() {
            if !starts_capitalized(words[idx]) {
                idx += 1;
                continue;
            }
            let mut end = idx + 1;
            while end < words.len() && starts_capitalized(words[end]) {
                end += 1;
            }
            for phrase_len in 1..=end - idx {
                let phrase = words[idx..idx + phrase_len].join(" ");
                if phrase.chars().filter(|c| c.is_alphabetic()).count() < 3 {
                    continue;
                }
                if phrase_len == 1 && is_bible_stop_word(words[idx]) {
                    continue;
                }
                let key = phrase.to_lowercase();
                let entry = counts.entry(key).or_insert((0, phrase.clone()));
                entry.0 += 1;
            }
            idx += 1;
        }
    }
    for (key, (count, form)) in counts {
        if count < 3 || by_key.contains_key(&key) {
            continue;
        }
        let category = if form.contains(' ') {
            GlossaryCategory::Phrase
        } else {
            GlossaryCategory::Other
        };
        by_key.insert(
            key,
            GlossaryCandidate {
                source_text: form,
                category,
                source_count: count,
            },
        );
    }

    let mut ranked: Vec<GlossaryCandidate> = by_key.into_values().collect();
    ranked.sort_by(|left, right| {
        candidate_priority(right)
            .cmp(&candidate_priority(left))
            .then_with(|| right.source_count.cmp(&left.source_count))
            .then_with(|| left.source_text.cmp(&right.source_text))
    });
    ranked.truncate(limit);
    ranked
}

fn candidate_priority(candidate: &GlossaryCandidate) -> usize {
    let mut score = candidate.source_count.min(40);
    if matches!(
        candidate.category,
        GlossaryCategory::Person | GlossaryCategory::Place | GlossaryCategory::Invented
    ) {
        score += 60;
    }
    if candidate.source_text.contains(' ') {
        score += 40;
    }
    if candidate.source_count >= 3 {
        score += 25;
    }
    score
}

fn starts_capitalized(word: &str) -> bool {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) if first.is_uppercase() => true,
        Some(first) if !first.is_alphabetic() => {
            chars.next().is_some_and(|second| second.is_uppercase())
        }
        _ => false,
    }
}

fn is_bible_stop_word(word: &str) -> bool {
    const STOP: &[&str] = &[
        "the", "a", "an", "and", "but", "or", "so", "yet", "for", "nor", "of", "in", "on", "at",
        "to", "from", "by", "with", "as", "is", "was", "were", "are", "be", "been", "he", "she",
        "it", "they", "we", "you", "i", "his", "her", "its", "their", "our", "this", "that",
        "these", "those", "then", "there", "here", "when", "where", "why", "how", "who", "what",
        "which", "if", "not", "no", "yes", "all", "any", "some", "one", "two", "three", "first",
        "second", "last", "next", "just", "only", "also",
    ];
    STOP.contains(&word.to_lowercase().as_str())
}

fn block_plain_text(block: &Block) -> String {
    let mut out = String::new();
    for run in &block.text_runs {
        out.push_str(&run.text);
    }
    out
}

fn pick_stratified_indices(indices: &[usize], max_samples: usize) -> Vec<usize> {
    if indices.len() <= max_samples {
        return indices.to_vec();
    }
    let mut picked = Vec::with_capacity(max_samples);
    let last = indices.len() - 1;
    for slot in 0..max_samples {
        let pos = (slot * last) / (max_samples - 1);
        let idx = indices[pos];
        if !picked.contains(&idx) {
            picked.push(idx);
        }
    }
    picked
}

fn normalize_proposal(
    raw: RawBibleResponse,
    max_entities: usize,
    max_glossary_terms: usize,
) -> BookBibleProposal {
    let mut seen_entities = HashSet::new();
    let mut entities = Vec::new();
    for item in raw.entities {
        let source_name = item.source_name.trim().to_string();
        let target_name = item.target_name.trim().to_string();
        if source_name.is_empty() || target_name.is_empty() {
            continue;
        }
        if !seen_entities.insert(source_name.to_lowercase()) {
            continue;
        }
        entities.push(BookBibleEntity {
            source_name,
            target_name,
            gender_target: item.gender_target.as_deref().and_then(parse_gender),
            role: clean_opt(item.role),
            notes: clean_opt(item.notes),
        });
        if entities.len() >= max_entities {
            break;
        }
    }

    let mut seen_terms = HashSet::new();
    let mut glossary_terms = Vec::new();
    for item in raw.glossary_terms {
        let source_text = item.source_text.trim().to_string();
        let target_text = item.target_text.trim().to_string();
        if source_text.is_empty() || target_text.is_empty() {
            continue;
        }
        if !seen_terms.insert(source_text.to_lowercase()) {
            continue;
        }
        let category = item
            .category
            .as_deref()
            .and_then(|raw| {
                raw.trim()
                    .to_ascii_lowercase()
                    .parse::<GlossaryCategory>()
                    .ok()
            })
            .unwrap_or(GlossaryCategory::Other);
        glossary_terms.push(BookBibleGlossaryTerm {
            source_text,
            target_text,
            category,
            notes: clean_opt(item.notes),
            case_sensitive: item.case_sensitive,
        });
        if glossary_terms.len() >= max_glossary_terms {
            break;
        }
    }

    let gender_of_unspecified_narrator = clean_opt(raw.style.gender_of_unspecified_narrator);
    let narrator_gender =
        clean_opt(raw.style.narrator_gender).or_else(|| gender_of_unspecified_narrator.clone());
    let style = BookBibleStyle {
        narration: clean_opt(raw.style.narration),
        narration_tense: clean_opt(raw.style.narration_tense),
        dialogue_default: clean_opt(raw.style.dialogue_default),
        loanword_policy: clean_opt(raw.style.loanword_policy),
        narrator_register: clean_opt(raw.style.narrator_register),
        preserve_anglicisms: raw.style.preserve_anglicisms,
        target_audience: clean_opt(raw.style.target_audience),
        gender_of_unspecified_narrator,
        do_not_translate: clean_vec(&raw.style.do_not_translate),
        preserve_punctuation: clean_vec(&raw.style.preserve_punctuation),
        free_text_instructions: clean_opt(raw.style.free_text_instructions),
        genre: raw.style.genre.as_deref().and_then(BookGenre::parse),
        tu_vy_pairs: clean_vec(&raw.style.tu_vy_pairs),
        banned_calques: clean_vec(&raw.style.banned_calques),
        rhythm_target: clean_opt(raw.style.rhythm_target),
        forbidden_register_words: clean_vec(&raw.style.forbidden_register_words),
        allowed_register_tone: normalize_register_tone(raw.style.allowed_register_tone),
        strict_echo_guard: raw.style.strict_echo_guard,
        echo_exceptions: clean_vec(&raw.style.echo_exceptions),
        wordplay_and_allusions: normalize_wordplay(raw.style.wordplay_and_allusions),
        chapter_recap: clean_opt(raw.style.chapter_recap),
        yo_policy: clean_opt(raw.style.yo_policy),
        narrator_gender,
        pov_map: raw
            .style
            .pov_map
            .into_iter()
            .filter(|r| !r.chapter_pattern.trim().is_empty())
            .collect(),
        nonbinary_strategy: clean_opt(raw.style.nonbinary_strategy),
        forbidden_variants: raw
            .style
            .forbidden_variants
            .into_iter()
            .filter(|v| !v.source.trim().is_empty() && !v.canonical.trim().is_empty())
            .collect(),
        tu_vy_matrix: raw
            .style
            .tu_vy_matrix
            .into_iter()
            .filter(|r| !r.from.trim().is_empty() && !r.to.trim().is_empty())
            .collect(),
        indeclinable_female_names: clean_vec(&raw.style.indeclinable_female_names),
    };

    BookBibleProposal {
        summary: clean_opt(raw.summary),
        entities,
        glossary_terms,
        style,
    }
}

fn normalize_register_tone(raw: Option<String>) -> Option<String> {
    let value = clean_opt(raw)?.to_ascii_lowercase();
    ALLOWED_REGISTER_TONES
        .contains(&value.as_str())
        .then_some(value)
}

fn normalize_wordplay(items: Vec<WordplayAllusion>) -> Vec<WordplayAllusion> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter_map(|item| {
            let source = item.source.trim().to_string();
            if source.is_empty() || !seen.insert(source.to_lowercase()) {
                return None;
            }
            Some(WordplayAllusion {
                source,
                kind: clean_opt(item.kind),
                ru_guidance: clean_opt(item.ru_guidance),
            })
        })
        .collect()
}

fn parse_gender(raw: &str) -> Option<EntityGender> {
    bookforge_core::entity::normalize_gender(raw)
}

fn clean_opt(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null"))
}

fn clean_vec(items: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in items {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn is_context_limit_error(err: &LlmError) -> bool {
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("context length")
        || lower.contains("maximum context")
        || lower.contains("too many tokens")
        || lower.contains("prompt is too long")
        || lower.contains("token limit")
        || lower.contains("http 413")
}

fn parse_json_response<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, LlmError> {
    let trimmed = raw.trim();
    if let Ok(parsed) = serde_json::from_str::<T>(trimmed) {
        return Ok(parsed);
    }
    let unfenced = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(str::trim)
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(trimmed);
    if let Ok(parsed) = serde_json::from_str::<T>(unfenced) {
        return Ok(parsed);
    }
    if let (Some(start), Some(end)) = (unfenced.find('{'), unfenced.rfind('}'))
        && start < end
        && let Ok(parsed) = serde_json::from_str::<T>(&unfenced[start..=end])
    {
        return Ok(parsed);
    }
    Err(LlmError::InvalidResponse(format!(
        "book bible returned invalid JSON: {}",
        trimmed.chars().take(180).collect::<String>()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompletionResponse, FinishReason, MockMode, MockProvider, ProviderCapabilities};
    use bookforge_core::ir::{
        BlockId, BlockKind, BookFormat, BookId, DomPath, Metadata, Section, SectionId, TextRun,
    };
    use std::sync::{Arc, Mutex};

    fn make_test_book() -> Book {
        let mut sections = Vec::new();
        let mut blocks = Vec::new();
        for i in 1..=8 {
            let sec_id = SectionId(format!("ch_{i}"));
            let b1 = BlockId(format!("b_{i}_1"));
            let b2 = BlockId(format!("b_{i}_2"));
            let t1 = "Plekhanov and Martov debated Economism in Iskra while Rabocheye Dyelo objected strenuously across Saint Petersburg.";
            let t2 =
                "In this chapter Plekhanov argues that Economism narrows political consciousness.";
            blocks.push(Block {
                id: b1.clone(),
                section_id: sec_id.clone(),
                kind: BlockKind::Paragraph,
                dom_path: DomPath(vec![i, 1]),
                text_runs: vec![TextRun {
                    id: format!("r_{i}_1"),
                    text: t1.to_string(),
                }],
                inline_marks: Vec::new(),
                protected_spans: Vec::new(),
                token_estimate: estimate_tokens(t1),
            });
            blocks.push(Block {
                id: b2.clone(),
                section_id: sec_id.clone(),
                kind: BlockKind::Paragraph,
                dom_path: DomPath(vec![i, 2]),
                text_runs: vec![TextRun {
                    id: format!("r_{i}_2"),
                    text: t2.to_string(),
                }],
                inline_marks: Vec::new(),
                protected_spans: Vec::new(),
                token_estimate: estimate_tokens(t2),
            });
            sections.push(Section {
                id: sec_id,
                href: format!("ch_{i}.xhtml"),
                spine_index: i - 1,
                title: Some(format!("Chapter {i}")),
                heading_level: Some(1),
                block_ids: vec![b1, b2],
                prev: (i > 1).then(|| SectionId(format!("ch_{}", i - 1))),
                next: (i < 8).then(|| SectionId(format!("ch_{}", i + 1))),
            });
        }
        Book {
            source_path: None,
            id: BookId("book_lenin".to_string()),
            format: BookFormat::Epub,
            metadata: Metadata {
                title: Some("What Is To Be Done?".to_string()),
                creators: vec!["V. I. Lenin".to_string()],
                language: Some("en".to_string()),
                ..Metadata::default()
            },
            manifest: Vec::new(),
            spine: Vec::new(),
            sections,
            blocks,
        }
    }

    #[test]
    fn draft_bible_links_quoted_echo_to_later_use_inside_budget() {
        let mut book = make_test_book();
        book.blocks[0].text_runs[0].text = "She called it burnishing an officer.".into();
        book.blocks[1].text_runs[0].text = "‘What do you mean?’ I asked. ‘Burnishing?’".into();
        book.blocks[14].text_runs[0].text = "A month later, still burnishing the officer.".into();
        let mut covered = HashSet::new();
        let hints = dialogue::callback_evidence(&book.blocks, 256, &mut covered);
        assert!(covered.contains("burnish"));
        assert!(hints.contains("burnishing an officer"));
        assert!(hints.contains("burnishing?"));
        assert!(hints.contains("a month later"));
        assert!(estimate_tokens(&hints) <= 256);
        assert!(dialogue::callback_evidence(&book.blocks, 10, &mut HashSet::new()).is_empty());
        let (digest, _, _) = digest_for_target(&book, "en", 14000, true);
        assert!(digest.contains(&hints));
        assert!(!digest.contains("- burnish |"));
        book.blocks[0].text_runs[0].text = "She used a burnishingtool.".into();
        assert!(dialogue::callback_evidence(&book.blocks, 256, &mut HashSet::new()).is_empty());
    }

    #[test]
    fn digest_mines_proper_nouns_and_samples_stratified_chapters() {
        let book = make_test_book();
        let (digest, detected, sampled) = build_book_bible_digest(&book, "English", 14_000);
        assert!(digest.contains("What Is To Be Done?"));
        assert!(digest.contains("V. I. Lenin"));
        assert!(digest.contains("Plekhanov"));
        assert!(detected >= 2);
        assert_eq!(sampled, 6);
        assert!(digest.contains("Section 1: Chapter 1"));
        assert!(digest.contains("Section 8: Chapter 8"));
    }

    #[tokio::test]
    async fn generate_book_bible_works_with_mock_provider() {
        let book = make_test_book();
        let provider = MockProvider::new(MockMode::Identity, "Italian");
        let cfg = BookBibleConfig::new(
            Some("English".to_string()),
            "Italian",
            "mock",
            "mock-identity",
        );
        let report = generate_book_bible(provider, &book, &cfg)
            .await
            .expect("mock book bible should succeed");
        assert!(report.proposal.summary.is_some());
        assert!(!report.proposal.entities.is_empty());
        assert!(!report.proposal.glossary_terms.is_empty());
        assert!(!report.proposal.style.is_empty());
        let sheet = report.proposal.style.to_style_sheet(
            GlossaryScopeKind::Book,
            Some("book_test".to_string()),
            "Italian",
        );
        assert_eq!(sheet.scope_kind, GlossaryScopeKind::Book);
        assert_eq!(sheet.scope_id.as_deref(), Some("book_test"));
    }

    #[tokio::test]
    async fn generate_book_bible_deduplicates_normalizes_and_retries_context_limit() {
        struct ScriptedBibleProvider {
            attempts: Arc<Mutex<usize>>,
        }
        impl LlmProvider for ScriptedBibleProvider {
            async fn complete(
                &self,
                _req: CompletionRequest,
            ) -> crate::provider::Result<CompletionResponse> {
                let mut n = self.attempts.lock().unwrap();
                *n += 1;
                if *n == 1 {
                    return Err(LlmError::Provider(
                        "HTTP 400: maximum context length exceeded".to_string(),
                    ));
                }
                Ok(CompletionResponse {
                    content: r#"```json
                    {
                      "summary": "Polemical historical monograph.",
                      "entities": [
                        {"source_name": "Plekhanov", "target_name": "Plechanov", "gender_target": "m", "role": "theorist", "notes": "Use Italian transliteration"},
                        {"source_name": "plekhanov", "target_name": "Plekhanov-dup", "gender_target": "m"},
                        {"source_name": "Iskra", "target_name": "Iskra", "gender_target": "f", "role": "newspaper"}
                      ],
                      "glossary_terms": [
                        {"source_text": "Economism", "target_text": "economicismo", "category": "style", "notes": "Lowercase"},
                        {"source_text": "economism", "target_text": "dup", "category": "other"}
                      ],
                      "style": {
                        "narration": "Sharp polemical non-fiction",
                        "narration_tense": "passato prossimo",
                        "do_not_translate": ["Iskra", "Iskra"],
                        "preserve_punctuation": ["« »", "’"],
                        "free_text_instructions": "Use Italian guillemets."
                      }
                    }
                    ```"#.to_string(),
                    input_tokens: Some(1200),
                    input_cached_tokens: Some(0),
                    output_tokens: Some(320),
                    finish_reason: FinishReason::Stop,
                    provider_latency_ms: 10,
                    raw: serde_json::Value::Null,
                })
            }

            fn capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities {
                    supports_json_response_format: true,
                    supports_usage_tokens: true,
                }
            }
        }

        let attempts = Arc::new(Mutex::new(0));
        let book = make_test_book();
        let cfg = BookBibleConfig::new(
            Some("English".to_string()),
            "Italian",
            "deepseek",
            "deepseek-flash",
        );
        let report = generate_book_bible(
            ScriptedBibleProvider {
                attempts: attempts.clone(),
            },
            &book,
            &cfg,
        )
        .await
        .expect("should recover from context limit and parse JSON");

        assert_eq!(*attempts.lock().unwrap(), 2);
        assert_eq!(report.proposal.entities.len(), 2);
        assert_eq!(report.proposal.entities[0].target_name, "Plechanov");
        assert_eq!(
            report.proposal.entities[0].gender_target,
            Some(EntityGender::Masculine)
        );
        assert_eq!(
            report.proposal.entities[1].gender_target,
            Some(EntityGender::Feminine)
        );
        assert_eq!(report.proposal.glossary_terms.len(), 1);
        assert_eq!(
            report.proposal.glossary_terms[0].category,
            GlossaryCategory::Style
        );
        assert_eq!(
            report.proposal.style.do_not_translate,
            vec!["Iskra".to_string()]
        );
        assert_eq!(report.input_tokens, 1200);
        assert_eq!(report.output_tokens, 320);
    }

    #[test]
    fn gender_aliases_parse_identically_in_bible_and_ru_prompts() {
        for raw in [
            "m",
            "male",
            "masculine",
            "he",
            "он",
            "м",
            "f",
            "female",
            "feminine",
            "she",
            "она",
            "ж",
            "n",
            "neuter",
            "neutral",
            "it",
            "оно",
            "ср",
            "they",
            "nonbinary",
            "они",
            "pl",
        ] {
            let core = bookforge_core::entity::normalize_gender(raw);
            assert_eq!(parse_gender(raw), core, "{raw}");
            let ru_qa = bookforge_ru_qa::normalize_gender(raw);
            let expected = core.map(|g| match g {
                EntityGender::Masculine => "he",
                EntityGender::Feminine => "she",
                EntityGender::Neuter => "it",
                EntityGender::PluralNonBinary => "they",
            });
            assert_eq!(ru_qa, expected, "{raw}");
        }
    }

    #[tokio::test]
    async fn ru_book_bible_uses_russian_template_and_contract() {
        struct CapturingBibleProvider {
            systems: Arc<Mutex<Vec<String>>>,
            templates: Arc<Mutex<Vec<String>>>,
        }
        impl LlmProvider for CapturingBibleProvider {
            async fn complete(
                &self,
                req: CompletionRequest,
            ) -> crate::provider::Result<CompletionResponse> {
                self.systems.lock().unwrap().push(req.system);
                self.templates
                    .lock()
                    .unwrap()
                    .push(req.metadata.prompt_template.unwrap_or_default());
                Ok(CompletionResponse {
                    content: r#"{
                      "summary": "Литературный роман.",
                      "entities": [
                        {"source_name": "Ann", "target_name": "Анна", "gender_target": "она"}
                      ],
                      "glossary_terms": [],
                      "style": {
                        "genre": "sci_fi",
                        "narrator_gender": "f",
                        "yo_policy": "keep",
                        "tu_vy_pairs": ["Анна ↔ читатель: вы"],
                        "banned_calques": ["делать разницу"]
                      }
                    }"#
                    .to_string(),
                    input_tokens: Some(10),
                    input_cached_tokens: Some(0),
                    output_tokens: Some(5),
                    finish_reason: FinishReason::Stop,
                    provider_latency_ms: 1,
                    raw: serde_json::Value::Null,
                })
            }
            fn capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities {
                    supports_json_response_format: true,
                    supports_usage_tokens: true,
                }
            }
        }

        let systems = Arc::new(Mutex::new(Vec::new()));
        let templates = Arc::new(Mutex::new(Vec::new()));
        let provider = CapturingBibleProvider {
            systems: systems.clone(),
            templates: templates.clone(),
        };
        let cfg = BookBibleConfig::new(Some("English".into()), "Russian", "test", "test");
        let report = generate_book_bible(provider, &make_test_book(), &cfg)
            .await
            .expect("ru bible should generate");
        let systems = systems.lock().unwrap();
        assert!(systems[0].contains("Ермоловичу"));
        assert!(systems[0].contains("[RU LITERARY & EDITORIAL CONTRACT]"));
        assert!(!systems[0].contains("Вашти"));
        assert!(!systems[0].contains("Артон"));
        assert_eq!(templates.lock().unwrap()[0], "book_bible_ru");
        assert_eq!(
            report.proposal.entities[0].gender_target,
            Some(EntityGender::Feminine)
        );
        assert_eq!(report.proposal.style.genre, Some(BookGenre::SciFi));
        let sheet = report.proposal.style.to_style_sheet(
            GlossaryScopeKind::Book,
            Some("book_x".into()),
            "Russian",
        );
        assert_eq!(sheet.genre, Some(BookGenre::SciFi));
        assert_eq!(sheet.narrator_gender.as_deref(), Some("f"));
        assert_eq!(sheet.yo_policy.as_deref(), Some("keep"));
        assert_eq!(sheet.tu_vy_pairs, vec!["Анна ↔ читатель: вы".to_string()]);
        assert_eq!(sheet.banned_calques, vec!["делать разницу".to_string()]);
    }

    #[test]
    fn narrator_gender_falls_back_to_unspecified_and_ignores_none() {
        let mut s = BookBibleStyle {
            gender_of_unspecified_narrator: Some("she".to_string()),
            narrator_gender: None,
            ..Default::default()
        };
        let sheet = s.to_style_sheet(GlossaryScopeKind::Book, Some("b".into()), "Russian");
        assert_eq!(sheet.narrator_gender.as_deref(), Some("f"));

        s.narrator_gender = Some("none".to_string());
        let sheet_none = s.to_style_sheet(GlossaryScopeKind::Book, Some("b".into()), "Russian");
        assert!(sheet_none.narrator_gender.is_none());
    }

    #[test]
    fn style_05_voice_fields_parse_and_render_voice_card() {
        assert_eq!(
            normalize_register_tone(Some("Austere_Alien".to_string())).as_deref(),
            Some("austere_alien")
        );
        assert_eq!(normalize_register_tone(Some("random".to_string())), None);

        let style = BookBibleStyle {
            narrator_register: Some("отстранённый, холодный".to_string()),
            banned_calques: vec!["делать разницу".to_string()],
            rhythm_target: Some("короткие рубленые фразы".to_string()),
            forbidden_register_words: vec!["короче".to_string(), "как бы".to_string()],
            allowed_register_tone: Some("austere_alien".to_string()),
            strict_echo_guard: Some(true),
            echo_exceptions: vec!["Пелена".to_string()],
            wordplay_and_allusions: vec![WordplayAllusion {
                source: "cut corners".to_string(),
                kind: Some("idiom".to_string()),
                ru_guidance: Some("срезать углы".to_string()),
            }],
            ..Default::default()
        };
        let card = render_voice_card(&style).expect("voice card");
        assert!(card.contains("ТОН: austere_alien"));
        assert!(card.contains("РИТМ: короткие рубленые фразы"));
        assert!(card.contains("ЗАПРЕЩЕНО: короче, как бы, делать разницу"));
        assert!(card.contains("намеренные рефрены сохраняй: Пелена"));
        assert!(card.contains("[cut corners (idiom)] → срезать углы"));

        let sheet = style.to_style_sheet(GlossaryScopeKind::Book, Some("b".into()), "Russian");
        let free = sheet.free_text_instructions.unwrap_or_default();
        assert!(free.contains("VOICE:"));
        assert!(free.contains("cut corners"));
    }

    #[test]
    fn w2_07_prioritizes_faction_terms_from_late_chapters() {
        let mut book = make_test_book();
        book.sections.clear();
        book.blocks.clear();
        let mut filler_index = 0usize;
        for chapter in 0..20 {
            let sec_id = SectionId(format!("ch_fill_{chapter}"));
            let mut block_ids = Vec::new();
            for _ in 0..6 {
                let name = format!("Filler{filler_index:03}x");
                filler_index += 1;
                let text = format!(
                    "{name} reported. {name} waited. {name} moved. {name} spoke. {name} left."
                );
                let block_id = BlockId(format!("b_fill_{}", block_ids.len()));
                block_ids.push(block_id.clone());
                book.blocks.push(Block {
                    id: block_id,
                    section_id: sec_id.clone(),
                    kind: BlockKind::Paragraph,
                    dom_path: DomPath(vec![chapter, block_ids.len()]),
                    text_runs: vec![TextRun {
                        id: "r0".to_string(),
                        text: text.clone(),
                    }],
                    inline_marks: Vec::new(),
                    protected_spans: Vec::new(),
                    token_estimate: estimate_tokens(&text),
                });
            }
            book.sections.push(Section {
                id: sec_id,
                href: format!("ch_fill_{chapter}.xhtml"),
                spine_index: chapter,
                title: Some(format!("Chapter {chapter}")),
                heading_level: Some(1),
                block_ids,
                prev: None,
                next: None,
            });
        }
        // Late chapter introduces the faction name only three times.
        let late_section = SectionId("ch_late_faction".to_string());
        let late_block_id = BlockId("b_late_faction".to_string());
        let late_text =
            "Resource Oversight watches. Resource Oversight signs. Resource Oversight remembers.";
        book.blocks.push(Block {
            id: late_block_id.clone(),
            section_id: late_section.clone(),
            kind: BlockKind::Paragraph,
            dom_path: DomPath(vec![99, 0]),
            text_runs: vec![TextRun {
                id: "r0".to_string(),
                text: late_text.to_string(),
            }],
            inline_marks: Vec::new(),
            protected_spans: Vec::new(),
            token_estimate: estimate_tokens(late_text),
        });
        book.sections.push(Section {
            id: late_section,
            href: "ch_late.xhtml".to_string(),
            spine_index: 20,
            title: Some("Late Chapter".to_string()),
            heading_level: Some(1),
            block_ids: vec![late_block_id],
            prev: None,
            next: None,
        });

        let (digest, detected, _) = build_book_bible_digest(&book, "English", 60_000);
        assert!(detected >= 1);
        assert!(
            digest.contains("Resource Oversight"),
            "late-chapter faction term must survive prioritization:\n{digest}"
        );
    }

    #[test]
    fn t_b14_scene_evidence_groups_reask_and_late_reference() {
        let mut book = make_test_book();
        book.sections.clear();
        book.blocks.clear();
        let texts = [
            ("ch1", "She spent the evening buffing the hull."),
            ("ch2", "— Buffing?"),
            ("ch3", "Resourcing was a different department."),
            ("ch4", "The resourcing operation continued."),
        ];
        for (i, (sec, text)) in texts.iter().enumerate() {
            let sec_id = SectionId((*sec).to_string());
            let bid = BlockId(format!("b_{i}"));
            book.blocks.push(Block {
                id: bid.clone(),
                section_id: sec_id.clone(),
                kind: BlockKind::Paragraph,
                dom_path: DomPath(vec![i, 0]),
                text_runs: vec![TextRun {
                    id: format!("r_{i}"),
                    text: (*text).to_string(),
                }],
                inline_marks: Vec::new(),
                protected_spans: Vec::new(),
                token_estimate: estimate_tokens(text),
            });
            book.sections.push(Section {
                id: sec_id,
                href: format!("{sec}.xhtml"),
                spine_index: i,
                title: Some(format!("Chapter {}", i + 1)),
                heading_level: Some(1),
                block_ids: vec![bid],
                prev: None,
                next: None,
            });
        }
        let digest = collect_scene_evidence_digest(&book, 900);
        assert!(digest.contains("Buffing?"), "{digest}");
        assert!(digest.contains("buffing the hull"), "{digest}");
        assert!(digest.to_lowercase().contains("resourcing"), "{digest}");
        let (full, _, _) = build_book_bible_digest(&book, "English", 14_000);
        assert!(full.contains("Scene Evidence Digest"), "{full}");
        assert!(full.contains("Buffing?"), "{full}");
    }
}
