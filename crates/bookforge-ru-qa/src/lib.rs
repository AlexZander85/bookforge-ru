//! `bookforge-ru-qa` — Pure-Rust EN→RU linguistic QA, typography, master
//! glossary validation, and preserved Russian editorial prompts.

pub mod acceptance;
pub mod bible_import;
pub mod bible_index;
pub mod gender;
pub mod glossary_master;
pub mod idiom_allusion_radar;
pub mod idiom_sense;
pub mod literary;
pub mod morph_qa;
pub mod numbers;
pub mod prompts_ru;
pub mod ru_features_qa;
pub mod script_guard;
pub mod style_drift;
#[cfg(feature = "syntax")]
pub mod syntax_parity;
pub mod term_drift;
pub mod typography;

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub use acceptance::{
    AcceptancePassport, CriterionStatus, PassportEvidence, build_passport,
    build_passport_with_evidence, sha256_file,
};
pub use bible_import::{LegacyBible, LegacyCharacter};
pub use bible_index::{
    GenderVerification, GlossaryCandidateItem, index_en_candidates, verify_bible_genders_en,
};
#[cfg(feature = "syntax")]
pub use ensyntax;
#[cfg(feature = "syntax")]
pub use gender::RuSyntaxChecker;
pub use gender::{
    GenderIssue, check_adjacent_gender_slips, check_adjacent_gender_slips_with_morph,
    check_first_person_gender_slips, check_first_person_gender_slips_with_morph,
    check_indeclinable_female_surnames, check_pair_and_addressee_gender_slips,
    check_pair_and_addressee_gender_slips_with_morph, honorific_gender, slavic_form_gender,
};
pub use glossary_master::{
    MasterGlossary, MasterGlossaryEntry, MasterGlossaryStats, embedded_glossary_byte_len,
    has_embedded_glossary, select_best_term, select_best_term_strict,
};
pub use idiom_allusion_radar::{
    IdiomAllusionReport, RadarConfig, RadarHit, RadarKind, scan_idiom_allusion_radar,
};
pub use morph_qa::{GlossaryCheckResult, MorphEngine, RhythmStats};
pub use numbers::missing_numbers;
pub use prompts_ru::{
    COMMON_RULES_FULL, CRITIC_PROMPT_TEMPLATE, EDITOR_PROMPT_TEMPLATE, FEW_SHOT_DRAMA_DIALOGUE,
    FEW_SHOT_FICTION_IRONY_YA, FEW_SHOT_FICTION_LITERARY, FEW_SHOT_FICTION_SCIFI_ACTION,
    FEW_SHOT_NONFICTION_BIO, FEW_SHOT_NONFICTION_BUSINESS, FEW_SHOT_NONFICTION_FINANCE,
    FEW_SHOT_NONFICTION_GENERAL, FEW_SHOT_NONFICTION_HEALTH, FEW_SHOT_NONFICTION_JOURNALISM,
    FEW_SHOT_NONFICTION_PSYCHOLOGY, FEW_SHOT_NONFICTION_SCIENCE, INSTRUCT_FICTION_FULL,
    INSTRUCT_NONFICTION_FULL, NEGATIVE_RULES_BLOCK, PROOFREADER_PROMPT_TEMPLATE,
    few_shot_for_genre, few_shot_for_subgenre, format_character_gender_ru,
    format_characters_block_ru, normalize_gender,
};
pub use ru_features_qa::{
    RuFeatureOptions, check_animacy, check_aspect_hint, check_nonbinary_first_person_slips,
    check_prep_case, check_register_colloquial, check_ru_features, check_tense_drift,
    check_tu_vy_drift, check_tu_vy_matrix_drift, strip_direct_speech,
};
pub use script_guard::{
    find_chat_artifacts, find_mixed_words, find_prompt_leaks, find_unexpected_latin_words,
    find_unpaired_markers,
};
pub use style_drift::{
    DriftIssue, StyleBookOptions, StyleFinding, check_register_clash, check_register_tone_clash,
    check_semantic_drift, check_semantic_drift_with_morph, check_style, check_style_debt,
    check_style_echo, check_style_with_book_options, check_style_with_morph, check_style_with_options,
};
#[cfg(feature = "syntax")]
pub use syntax_parity::{
    SyntaxParityStats, analyze_syntax_parity, check_clause_parity, check_ru_syntax_quality,
    check_syntax_parity_checks,
};
pub use term_drift::{BookDriftReport, check_book_term_drift, check_forbidden_variants};
pub use typography::{
    TypographyIssue, YoPolicy, check_latin_name_leaks, check_typography, fix_latin_name_leaks,
    postprocess_russian_text, postprocess_russian_text_with_yo,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MqmDimension {
    Accuracy,
    Terminology,
    Fluency,
    Style,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
    Hint,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuQaFinding {
    pub code: String,
    pub dimension: MqmDimension,
    pub severity: Severity,
    pub message: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuQaReport {
    pub en_sentences: usize,
    pub ru_sentences: usize,
    pub rhythm_score: Option<f64>,
    pub glossary_expected: usize,
    pub glossary_matched: usize,
    pub unknown_words: Vec<String>,
    pub findings: Vec<RuQaFinding>,
}

impl RuQaReport {
    pub fn error_count(&self) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .count()
    }

    pub fn warning_count(&self) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == Severity::Warning)
            .count()
    }
}

/// Runs the full pure-Rust EN→RU quality audit over one source/target segment pair.
pub fn audit_pair(
    src: &str,
    tgt: &str,
    glossary: &[(String, String)],
    protected_latin: &HashSet<String>,
    morph: &MorphEngine,
) -> RuQaReport {
    audit_pair_with_options(
        src,
        tgt,
        glossary,
        protected_latin,
        morph,
        &RuFeatureOptions::default(),
    )
}

/// Same audit with explicit N8-01..N8-03 feature context (style-sheet
/// `tu_vy_pairs` and `do_not_translate` proper names).
pub fn audit_pair_with_options(
    src: &str,
    tgt: &str,
    glossary: &[(String, String)],
    protected_latin: &HashSet<String>,
    morph: &MorphEngine,
    feature_options: &RuFeatureOptions<'_>,
) -> RuQaReport {
    let mut findings = Vec::new();
    let en_sentences = morph.count_sentences_en(src);
    let rhythm = morph.sentence_rhythm_ru(tgt);
    let ru_sentences = rhythm.sentence_count;
    let refrain = (en_sentences >= 3)
        .then(|| literary::motifs::refrain(src, tgt, morph))
        .flatten();
    if let Some((original, translated)) = refrain
        && translated < original
    {
        findings.push(RuQaFinding {
            code: "MOTIF-REFRAIN".into(),
            dimension: MqmDimension::Style,
            severity: Severity::Warning,
            message: format!("Проверьте повтор: в оригинале {original}, в переводе {translated}"),
            snippet: src.chars().take(120).collect(),
        });
    }
    // Calibrated on Shroud v2 + 15 published Russian books (53k blocks):
    // Orwell's 1984 triggers at score=0.443/0.635 on normal 4-sentence prose.
    // Downgrade to Hint in nonfiction and tighten the fiction floor.
    if !refrain.is_some_and(|(original, translated)| original == translated)
        && (rhythm.rhythm_score.is_some_and(|score| score < 0.35)
            || (rhythm.monotonous_run && rhythm.rhythm_score.is_some_and(|score| score < 0.50)))
    {
        findings.push(RuQaFinding {
            code: "RHYTHM-MONOTONOUS".into(),
            dimension: MqmDimension::Style,
            severity: if feature_options.is_nonfiction {
                Severity::Hint
            } else {
                Severity::Warning
            },
            message: "Monotonous sentence rhythm (low CV score or close-length run)".into(),
            snippet: format!(
                "sentences={}, score={:?}",
                rhythm.sentence_count, rhythm.rhythm_score
            ),
        });
    }

    // 1. Prompt leaks & AI chat artifacts
    for leak in find_prompt_leaks(tgt) {
        findings.push(RuQaFinding {
            code: "PROMPT-LEAK".into(),
            dimension: MqmDimension::Accuracy,
            severity: Severity::Error,
            message: "Leaked prompt/system instruction in Russian output".into(),
            snippet: leak,
        });
    }
    for art in find_chat_artifacts(tgt) {
        findings.push(RuQaFinding {
            code: "CHAT-ARTIFACT".into(),
            dimension: MqmDimension::Accuracy,
            severity: Severity::Error,
            message: "AI chatter or citation artifact in Russian output".into(),
            snippet: art,
        });
    }

    // 2. Mixed-alphabet slips & unexpected Latin words
    for w in find_mixed_words(tgt, protected_latin) {
        findings.push(RuQaFinding {
            code: "SCRIPT-MIXED".into(),
            dimension: MqmDimension::Fluency,
            severity: Severity::Error,
            message: "Word mixes Cyrillic and Latin letters".into(),
            snippet: w,
        });
    }
    const EN_CITATION_STOPWORDS: &[&str] = &[
        "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "in", "is", "of", "on",
        "or", "the", "to", "with",
    ];
    let has_cap_latin = feature_options.is_nonfiction
        && find_unexpected_latin_words(tgt, protected_latin)
            .iter()
            .any(|tok| tok.chars().next().is_some_and(|c| c.is_ascii_uppercase()));
    for w in find_unexpected_latin_words(tgt, protected_latin) {
        // Nonfiction routinely keeps brands, genes, orgs and bibliography titles
        // in Latin (`CRISPR`, `OpenAI`, `Genentech`), plus short English function
        // words (`of`, `the`, `and`, `by`) inside those cited titles.
        if feature_options.is_nonfiction
            && (w.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                || (has_cap_latin && EN_CITATION_STOPWORDS.contains(&w.as_str())))
        {
            continue;
        }
        findings.push(RuQaFinding {
            code: "SCRIPT-LATIN".into(),
            dimension: MqmDimension::Fluency,
            severity: Severity::Warning,
            message: "Unexpected Latin word inside Russian text".into(),
            snippet: w,
        });
    }

    // 3. Numbers & times
    for n in missing_numbers(src, tgt) {
        findings.push(RuQaFinding {
            code: "NUMBER-MISSING".into(),
            dimension: MqmDimension::Accuracy,
            severity: Severity::Warning,
            message: "Number or time from source not matched in Russian".into(),
            snippet: n,
        });
    }

    // 4. Typography
    for t in check_typography(tgt) {
        findings.push(RuQaFinding {
            code: t.code.into(),
            dimension: MqmDimension::Fluency,
            severity: Severity::Hint,
            message: "Russian typography issue".into(),
            snippet: t.snippet,
        });
    }

    // 5. Paired EN↔RU style, calques, bureaucracy, grammar, register
    // `translationese-v1` fires 7.5x more on published nonfiction (48.2/1k vs
    // 6.4/1k in fiction), so keep it fiction-only until domain-retrained.
    if !feature_options.is_nonfiction
        && !feature_options.austere_register
        && refrain.is_none()
        && let Some(hint) = literary::translationese::review(src, tgt, morph)
    {
        findings.push(hint);
    }
    let book_style_options = StyleBookOptions {
        austere_register: feature_options.austere_register,
        allowed_register_tone: feature_options.allowed_register_tone,
        narrator_register: feature_options.narrator_register,
        strict_echo_guard: feature_options.strict_echo_guard,
        allowed_refrains: feature_options.allowed_refrains,
        is_nonfiction: feature_options.is_nonfiction,
    };
    for s in check_style_with_book_options(src, tgt, Some(morph), &book_style_options) {
        let severity = match s.severity {
            "major" => Severity::Warning,
            "minor" => Severity::Hint,
            _ => Severity::Hint,
        };
        let dim = match s.category {
            "grammar" => MqmDimension::Fluency,
            _ => MqmDimension::Style,
        };
        findings.push(RuQaFinding {
            code: s.code.into(),
            dimension: dim,
            severity,
            message: if s.mirrored_from_source {
                format!("{} (mirrored from source)", s.category)
            } else {
                format!("{} issue", s.category)
            },
            snippet: s.snippet,
        });
    }

    // 6. Polarity & modality drift candidates
    if !src.is_empty() && !tgt.is_empty() {
        findings.extend(literary::events::compare(src, tgt, glossary, morph));
    }
    for d in check_semantic_drift_with_morph(src, tgt, morph) {
        findings.push(RuQaFinding {
            code: d.code.into(),
            dimension: MqmDimension::Accuracy,
            severity: Severity::Warning,
            message: d.detail,
            snippet: String::new(),
        });
    }

    // 7. Unknown Russian words (LLM typos / non-words via rumorph)
    let mut allowed_ru: HashSet<String> = HashSet::new();
    for (_, ru) in glossary {
        for tok in ru.split_whitespace() {
            let clean = tok
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            if !clean.is_empty() {
                allowed_ru.insert(clean);
            }
        }
    }
    for term in feature_options.do_not_translate {
        for tok in term.split_whitespace() {
            let clean = tok
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            if !clean.is_empty() {
                allowed_ru.insert(clean);
            }
        }
    }
    let unknown_words = morph.unknown_russian_words(tgt, &allowed_ru);
    for w in &unknown_words {
        findings.push(RuQaFinding {
            code: "SPELL-UNKNOWN".into(),
            dimension: MqmDimension::Fluency,
            severity: Severity::Warning,
            message: "Lowercase word not found in Russian OpenCorpora/Wiktionary dictionary".into(),
            snippet: w.clone(),
        });
    }

    // 8. Glossary compliance (Aho-Corasick + rumorph/enmorph lemma rescue)
    let gl = morph.check_glossary_compliance(src, tgt, glossary);
    for m in gl.missing {
        findings.push(RuQaFinding {
            code: "GLOSSARY-MISSING".into(),
            dimension: MqmDimension::Terminology,
            severity: Severity::Warning,
            message: "Approved glossary translation not found in segment".into(),
            snippet: m,
        });
    }

    // 9. N8-01..N8-03 embedded morphology (tu/vy, tense/aspect, animacy/prep case)
    findings.extend(check_ru_features(src, tgt, morph, feature_options));

    RuQaReport {
        en_sentences,
        ru_sentences,
        rhythm_score: rhythm.rhythm_score,
        glossary_expected: gl.expected,
        glossary_matched: gl.matched,
        unknown_words,
        findings,
    }
}

/// Full audit including N8-04/N8-05 embedded syntax checks. Missing parsers
/// (`None`) silently skip the syntax findings.
#[cfg(feature = "syntax")]
#[allow(clippy::too_many_arguments)]
pub fn audit_pair_with_syntax(
    src: &str,
    tgt: &str,
    glossary: &[(String, String)],
    protected_latin: &HashSet<String>,
    morph: &MorphEngine,
    feature_options: &RuFeatureOptions<'_>,
    ru_syntax: Option<&RuSyntaxChecker>,
    en_syntax: Option<&ensyntax::Parser>,
) -> RuQaReport {
    let mut report =
        audit_pair_with_options(src, tgt, glossary, protected_latin, morph, feature_options);
    report
        .findings
        .extend(syntax_parity::check_syntax_parity_checks(
            src,
            tgt,
            ru_syntax.map(RuSyntaxChecker::parser),
            en_syntax,
            morph,
        ));
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postprocess_preserves_emdash_spacing_and_fixes_calques() {
        let input = "-Привет, — сказал он. Он был человеком, который поднял свою голову .\n\n\n[СБОЙ: test]";
        let out = postprocess_russian_text(input);
        assert_eq!(
            out,
            "— Привет,\u{00a0}— сказал он. Он был человеком, который поднял свою голову."
        );
    }

    #[test]
    fn script_guard_catches_mixed_words_and_leaks() {
        let protected = HashSet::new();
        assert_eq!(
            find_mixed_words("Он dошёл до NASA и eBook.", &protected),
            vec!["dошёл"]
        );
        assert_eq!(
            find_unexpected_latin_words("Он зашёл в NASA и lobby.", &protected),
            vec!["lobby"]
        );
        assert!(!find_prompt_leaks("ПАМЯТЬ О КНИГЕ (следует соблюдать точно)").is_empty());
        assert!(!find_chat_artifacts("Конечно! Вот мой перевод:").is_empty());
    }

    #[test]
    fn numbers_handles_separators_times_and_words() {
        assert!(
            missing_numbers("Scale 1:24,000 at 5:39 P.M.", "Масштаб 1:24 000 в 17:39.").is_empty()
        );
        assert!(
            missing_numbers(
                "It was #1 in 3D tech.",
                "Она была первой в трёхмерных технологиях."
            )
            .is_empty()
        );
        assert_eq!(
            missing_numbers("In 1945 they lost 48.6M.", "В том году они всё потеряли."),
            vec!["1945", "48.6"]
        );
    }

    #[test]
    fn style_and_drift_detect_calques_and_negation_drop() {
        let st = check_style(
            "This is important to note.",
            "Важно отметить, что в настоящее время по окончанию работ он принял решение.",
        );
        let codes: Vec<&str> = st.iter().map(|f| f.code).collect();
        assert!(codes.contains(&"GOV-01"));
        assert!(codes.contains(&"KANC-03"));
        let stamp = st.iter().find(|f| f.code == "STAMP-02").unwrap();
        assert!(stamp.mirrored_from_source);

        let drift = check_semantic_drift("He did not never leave.", "Он ушёл.");
        assert!(drift.iter().any(|d| d.code == "DRIFT-NEG-DROP"));
    }

    #[test]
    fn format_character_gender_uses_verb_example() {
        assert_eq!(
            format_character_gender_ru("Вашти", "female").as_deref(),
            Some("Вашти — она (сказала)")
        );
        assert_eq!(
            format_character_gender_ru("Артон", "м").as_deref(),
            Some("Артон — он (сказал)")
        );
    }

    #[test]
    fn morph_engine_catches_typos_glossary_and_bad_agreement() {
        let morph = MorphEngine::bundled().expect("bundled rumorph/enmorph/anyseg");
        assert_eq!(
            morph.count_sentences_en("Dr. Smith arrived at 5 p.m. He smiled."),
            2
        );
        assert_eq!(
            morph.count_sentences_ru("Доктор Смит приехал в 17:00. Он улыбнулся."),
            2
        );

        let unknown =
            morph.unknown_russian_words("Лодка окрыпляла берег, а он кряхтял.", &HashSet::new());
        assert!(unknown.contains(&"окрыпляла".to_string()));
        assert!(unknown.contains(&"кряхтял".to_string()));

        assert!(!morph.ru_phrase_has_valid_agreement("новый актера"));
        assert!(morph.ru_phrase_has_valid_agreement("новый актёр"));

        let gl = vec![("alien clay".to_string(), "чужая глина".to_string())];
        let rep = morph.check_glossary_compliance(
            "He stepped onto the alien clay.",
            "Он ступил на чужую глину.",
            &gl,
        );
        assert_eq!(rep.expected, 1);
        assert_eq!(rep.matched, 1);
        assert!(rep.missing.is_empty());
    }

    #[test]
    fn master_glossary_selector_picks_genre_tag() {
        let opts = "узы::lit || облигация::biz || связь::gen";
        assert_eq!(select_best_term(opts, "biz"), "облигация");
        assert_eq!(select_best_term(opts, "lit"), "узы");
        assert_eq!(select_best_term(opts, "sci"), "связь");
    }

    #[test]
    fn rhythm_calibration_ignores_varied_paragraphs_and_3_sentence_runs() {
        let morph = MorphEngine::bundled().expect("bundled rumorph/enmorph/anyseg");
        let protected = HashSet::new();
        // Long varied paragraph containing a 3-sentence run of close lengths (score ~1.0).
        let varied = "Далеко внизу клубилась глухая, непроницаемая бездна, куда мы уже трижды спускали тяжёлые исследовательские зонды, не получив взамен ни единого осмысленного сигнала. Мы ждали. Она молчала. Старик кивнул. После этого вся команда ещё два часа перебирала журналы телеметрии, сверяя скачки давления с графиками магнитных бурь над южным полюсом, и никто не рискнул произнести ни слова, пока приборы не вышли на ровный режим.";
        let rep = audit_pair(varied, varied, &[], &protected, &morph);
        assert!(
            !rep.findings.iter().any(|f| f.code == "RHYTHM-MONOTONOUS"),
            "varied paragraph must not trigger RHYTHM-MONOTONOUS: {:?}",
            rep.findings
        );

        // Short 3-sentence dialogue beat (score = None).
        let short = "Мы ждали. Она молчала. Старик кивнул.";
        let rep_short = audit_pair(short, short, &[], &protected, &morph);
        assert!(
            !rep_short
                .findings
                .iter()
                .any(|f| f.code == "RHYTHM-MONOTONOUS"),
            "3-sentence beat must not trigger RHYTHM-MONOTONOUS: {:?}",
            rep_short.findings
        );

        // Genuinely uniform paragraph (4+ sentences of near-identical length).
        let flat = "Дверь тихо открылась в темноту. Свет слабо упал на пол. Ветер лениво тронул старые шторы. Тень медленно двинулась вдоль стены. Кот молча прыгнул на стол.";
        let rep_flat = audit_pair(flat, flat, &[], &protected, &morph);
        assert!(
            rep_flat
                .findings
                .iter()
                .any(|f| f.code == "RHYTHM-MONOTONOUS"),
            "genuinely flat paragraph must trigger RHYTHM-MONOTONOUS: {:?}",
            rep_flat.findings
        );
    }
}
