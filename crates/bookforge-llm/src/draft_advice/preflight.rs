use super::DraftAdvice;
use crate::TranslationRunConfig;
use bookforge_core::{PromptVersion, marker::strip_marker_tokens};
use std::collections::BTreeMap;
use std::sync::LazyLock;

mod planner;
pub use planner::AdviceStats;
use planner::{Kind, Signal};

const LEGACY_BATCH: &str = "batch_v5_enru_846bcab3";
const LEGACY_SEGMENT: &str = "v3_enru_846bcab3";
const V1_BATCH: &str = "batch_v5_enru_846bcab3_n9ee7402c";
const V1_SEGMENT: &str = "v3_enru_846bcab3_n9ee7402c";
const BATCH: &str = "batch_v5_enru_846bcab3_n8ef57352";
const SEGMENT: &str = "v3_enru_846bcab3_n8ef57352";
const DECISION_BATCH: &str = "batch_v5_enru_3a3d92db_n8ef57352";
const DECISION_SEGMENT: &str = "v3_enru_3a3d92db_n8ef57352";
const LITERARY_BATCH: &str = "batch_v5_enru_3a3d92db_n8ef57352_lit1";
const LITERARY_SEGMENT: &str = "v3_enru_3a3d92db_n8ef57352_lit1";
const CONTEXT_BATCH: &str = "batch_v5_enru_3a3d92db_n8ef57352_lit1_ctx1";
const CONTEXT_SEGMENT: &str = "v3_enru_3a3d92db_n8ef57352_lit1_ctx1";
const SENSE_BATCH: &str = "batch_v5_enru_3a3d92db_n8ef57352_lit1_ctx1_sense1";
const SENSE_SEGMENT: &str = "v3_enru_3a3d92db_n8ef57352_lit1_ctx1_sense1";
const LITE_BATCH: &str = "batch_v5_enru_3a3d92db_n8ef57352_lit1_ctx1_sense1lite";
const LITE_SEGMENT: &str = "v3_enru_3a3d92db_n8ef57352_lit1_ctx1_sense1lite";
const V2_BATCH: &str = "batch_v5_enru_3a3d92db_n8ef57352_lit1_ctx1_sense2";
const V2_SEGMENT: &str = "v3_enru_3a3d92db_n8ef57352_lit1_ctx1_sense2";
const V2_LITE_BATCH: &str = "batch_v5_enru_3a3d92db_n8ef57352_lit1_ctx1_sense2lite";
const V2_LITE_SEGMENT: &str = "v3_enru_3a3d92db_n8ef57352_lit1_ctx1_sense2lite";
const MIN_BYTES: usize = 116;
const HEADER: &str = "По порядку блоков, если уместно. Согласуй форму:";
static MODEL: LazyLock<DraftAdvice> = LazyLock::new(|| {
    DraftAdvice::from_json(include_str!("../../data/enru-v1.json")).expect("validated EN→RU model")
});
static DECISIONS: LazyLock<DraftAdvice> = LazyLock::new(|| {
    DraftAdvice::from_json(include_str!("../../data/enru-v2.json"))
        .expect("validated EN→RU decisions")
});

fn english(source: &str) -> bool {
    matches!(
        source
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "en" | "eng" | "english"
    )
}

fn explicit(source: Option<&str>) -> Option<&str> {
    source.filter(|s| !s.trim().is_empty() && !s.trim().eq_ignore_ascii_case("auto"))
}

pub fn english_source(source: Option<&str>, metadata: Option<&str>) -> bool {
    explicit(source).or(metadata).is_some_and(english)
}

/// Persist the choice before computing the cache namespace. Resume uses that same version.
pub fn prompt_version(
    batch: bool,
    source: Option<&str>,
    metadata: Option<&str>,
    target: &str,
) -> &'static str {
    let enabled = crate::is_russian_target(target)
        && english_source(source, metadata)
        && std::env::var("BOOKFORGE_DRAFT_ADVICE").as_deref() != Ok("0");
    match (batch, enabled) {
        (true, true) if bookforge_ru_qa::idiom_sense::EMBEDDED => planner::BATCH,
        (false, true) if bookforge_ru_qa::idiom_sense::EMBEDDED => planner::SEGMENT,
        (true, true) => planner::LITE_BATCH,
        (false, true) => planner::LITE_SEGMENT,
        (true, false) => PromptVersion::BatchV5.as_str(),
        (false, false) => PromptVersion::V3.as_str(),
    }
}

pub(crate) fn planned(config: &TranslationRunConfig) -> bool {
    planner::base(&config.prompt_version).is_some() && enabled(config)
}

fn enabled(config: &TranslationRunConfig) -> bool {
    matches!(
        planner::base(&config.prompt_version).unwrap_or(&config.prompt_version),
        V2_BATCH
            | V2_SEGMENT
            | V2_LITE_BATCH
            | V2_LITE_SEGMENT
            | SENSE_BATCH
            | SENSE_SEGMENT
            | LITE_BATCH
            | LITE_SEGMENT
            | CONTEXT_BATCH
            | CONTEXT_SEGMENT
            | LITERARY_BATCH
            | LITERARY_SEGMENT
            | DECISION_BATCH
            | DECISION_SEGMENT
            | BATCH
            | SEGMENT
            | V1_BATCH
            | V1_SEGMENT
            | LEGACY_BATCH
            | LEGACY_SEGMENT
    ) && crate::is_russian_target(&config.target_language)
        && explicit(config.source_language.as_deref()).is_none_or(english)
}

fn budget(bytes: usize) -> usize {
    // Include a small fixed allowance for the existing prompt scaffold.
    let n = (bytes / 20 + 85).min(480);
    if n < MIN_BYTES { 0 } else { n }
}

/// Reserve an upper bound in the incremental planner without recomputing predictions on each prefix.
pub(crate) fn reserve_tokens(
    config: &TranslationRunConfig,
    sizes: impl Iterator<Item = usize>,
) -> usize {
    if !enabled(config) {
        return 0;
    }
    budget(sizes.sum()).div_ceil(4)
}

fn modal(text: &str) -> Option<&'static str> {
    let normalized = text.to_ascii_lowercase().replace('’', "'");
    let clean = normalized.trim_matches(|c: char| !c.is_ascii_alphabetic());
    let words: Vec<_> = clean.split_whitespace().collect();
    if words
        .windows(2)
        .any(|w| matches!(w, ["must", "not"] | ["need", "not"]))
        || words.iter().any(|w| matches!(*w, "mustn't" | "needn't"))
        || words
            .windows(3)
            .any(|w| matches!(w, ["don't" | "doesn't" | "didn't", "have" | "need", "to"]))
    {
        return Some("Различай запрет и отсутствие необходимости.");
    }
    if words
        .windows(2)
        .any(|w| matches!(w, ["not", "until"] | ["no", "longer"]))
    {
        return Some("Сохрани границу во времени и смысл отрицания.");
    }
    None
}

fn suggestions(text: &str, version: &str) -> Option<(u8, String)> {
    propose(text, version, &mut Signal::default())
}

fn propose(text: &str, version: &str, signal: &mut Signal) -> Option<(u8, String)> {
    use bookforge_ru_qa::idiom_sense::spectrum::{self, Reading};
    let expanded = matches!(
        version,
        V2_BATCH | V2_SEGMENT | V2_LITE_BATCH | V2_LITE_SEGMENT
    );
    let sense = matches!(
        version,
        SENSE_BATCH | SENSE_SEGMENT | LITE_BATCH | LITE_SEGMENT
    );
    let syntax = matches!(version, SENSE_BATCH | SENSE_SEGMENT | V2_BATCH | V2_SEGMENT);
    let contextual = expanded || sense || matches!(version, CONTEXT_BATCH | CONTEXT_SEGMENT);
    let version = if contextual { LITERARY_BATCH } else { version };
    if let Some(hint) = modal(text) {
        signal.set(Kind::Modal, 1.);
        return Some((4, hint.into()));
    }
    let collocation = match version {
        LITERARY_BATCH | LITERARY_SEGMENT | DECISION_BATCH | DECISION_SEGMENT | BATCH | SEGMENT => {
            bookforge_ru_qa::literary::naturalness::draft_phrase(text)
        }
        V1_BATCH | V1_SEGMENT => bookforge_ru_qa::literary::naturalness::legacy_draft_phrase(text),
        _ => None,
    };
    if let Some(phrase) = collocation {
        signal.set(Kind::Phrase, 0.9);
        return Some((3, format!("Возможный оборот «{phrase}».")));
    }
    let mut matched = false;
    if contextual && text.len() <= 4096 {
        let mut hits = bookforge_ru_qa::idiom_allusion_radar::local_matches(text).peekable();
        matched = hits.peek().is_some();
        if expanded
            && matched
            && let Some(d) = spectrum::best(text, syntax)
        {
            match d.sense {
                Reading::Wordplay => signal.set(Kind::Play, 0.95),
                Reading::Uncertain => signal.set(Kind::Idiom, 0.55),
                Reading::Standard => signal.set(Kind::Idiom, 0.80),
                _ => signal.set(
                    Kind::Idiom,
                    if d.dependency || d.reference {
                        0.95
                    } else {
                        0.85
                    },
                ),
            }
            let mut note = if d.sense == Reading::Standard {
                format!("Если «{}» — идиома: {}", d.label, d.hint)
            } else {
                format!("«{}». {}", d.label, d.hint)
            };
            if note.len() > 280 {
                note = if d.sense == Reading::Wordplay {
                    format!("«{}». Сохрани оба смысла и исходный образ.", d.label)
                } else {
                    format!("«{}». Проверь смысл по контексту.", d.label)
                };
            }
            return Some((3, note));
        }
        if sense
            && matched
            && let Some(decision) = bookforge_ru_qa::idiom_sense::best(text, syntax)
        {
            return Some((3, format!("«{}». {}", decision.label, decision.hint)));
        }
        if let Some((label, _, ru)) = hits.find(|(_, category, _)| *category == "idiom") {
            signal.set(Kind::Idiom, 0.65);
            if let Some(options) = crate::idiom_radar::ambiguous_meanings(label) {
                return Some((3, format!("«{label}». {options}")));
            }
            let note = format!("Если «{label}» — идиома: {ru}");
            return Some((
                3,
                if note.len() <= 280 {
                    note
                } else {
                    format!("Проверь прямой и переносный смысл «{label}».")
                },
            ));
        }
    }
    let active = if matches!(
        version,
        LITERARY_BATCH | LITERARY_SEGMENT | DECISION_BATCH | DECISION_SEGMENT
    ) {
        &DECISIONS
    } else {
        &MODEL
    };
    let preview = active.analyze(text, true);
    if let Some((en, ru)) = preview.expression {
        let confidence = active
            .phrases
            .get(en)
            .map_or(0.7, |p| (p.count as f64 + 1.) / (p.total as f64 + 2.));
        signal.set(Kind::Phrase, confidence);
        let priority = if en.contains('*') || en.split_whitespace().count() >= 3 {
            3
        } else {
            2
        };
        return Some((priority, format!("{} → {ru}", en.replace(" * ", " … "))));
    }
    if matches!(version, LITERARY_BATCH | LITERARY_SEGMENT)
        && preview.hint.is_none_or(repetition_hint)
        && let Some(pattern) = literary_pattern(text)
    {
        signal.set(Kind::Parallel, 0.90);
        return Some((1, pattern.advice().to_owned()));
    }
    if let Some(hint) = preview.hint {
        let score = preview
            .scores
            .iter()
            .find_map(|(name, p)| (active.models[*name].hint == hint).then_some(*p));
        signal.set(Kind::Style, score.unwrap_or(0.65));
        return Some((1, hint.to_owned()));
    }
    if contextual && !matched && text.len() <= 4096 {
        signal.set(Kind::Focus, 0.8);
        return super::context::hint(text).map(|s| (0, s.to_owned()));
    }
    None
}

fn propose_current(text: &str, version: &str, signal: &mut Signal) -> Option<(u8, String)> {
    use bookforge_ru_qa::style_drift::{
        choice_question, possible_negative_inference, shot_without_outcome,
    };
    if possible_negative_inference(text) {
        signal.set(Kind::Modal, 1.);
        return Some((4, "Must not: запрет или догадка «видимо, не…»?".into()));
    }
    if text.len() <= 4096 {
        let hint = match (choice_question(text), shot_without_outcome(text)) {
            (true, true) => Some("Важно, какой именно. Shot не обязательно насмерть."),
            (true, false) => Some("Сохрани вопрос о том, какой именно вариант важен."),
            (false, true) => Some("Shot: не добавляй гибель без подтверждения."),
            _ => None,
        };
        if let Some(hint) = hint
            && modal(text).is_none()
        {
            signal.set(Kind::Focus, 0.9);
            return Some((0, hint.into()));
        }
    }
    propose(text, version, signal)
}

pub fn context_preview(text: &str) -> Option<(u8, String)> {
    let version = if bookforge_ru_qa::idiom_sense::EMBEDDED {
        V2_BATCH
    } else {
        V2_LITE_BATCH
    };
    propose_current(
        strip_marker_tokens(text).trim(),
        version,
        &mut Signal::default(),
    )
}

fn literary_pattern(text: &str) -> Option<bookforge_ru_qa::literary::parallel::Pattern> {
    static MORPH: LazyLock<Option<bookforge_ru_qa::MorphEngine>> =
        LazyLock::new(|| bookforge_ru_qa::MorphEngine::bundled().ok());
    if text.len() > 4096 || !text.contains(['.', '!', '?', '…']) {
        return None;
    }
    bookforge_ru_qa::literary::parallel::detect(text, MORPH.as_ref()?)
}

fn repetition_hint(hint: &str) -> bool {
    ["subject", "mixed", "poss_dep"]
        .iter()
        .any(|key| DECISIONS.models[*key].hint == hint)
}

fn conflicts_with_refrain(text: &str, hint: &str, allowed: &[String]) -> bool {
    repetition_hint(hint) && bookforge_ru_qa::literary::motifs::protected_opening(text, allowed)
}

pub(crate) fn append_notes<'a>(
    extra: &mut String,
    config: &TranslationRunConfig,
    section: &str,
    blocks: impl Iterator<Item = (&'a str, &'a str, &'a str, &'a str)> + Clone,
) -> AdviceStats {
    if !enabled(config) {
        return AdviceStats::default();
    }
    let cap = budget(blocks.clone().map(|(_, text, _, _)| text.len()).sum());
    if let Some(base) = planner::base(&config.prompt_version) {
        return planner::append(extra, config, section, base, blocks, cap);
    }
    if cap == 0 {
        return AdviceStats::default();
    }
    let mut groups = BTreeMap::<(u8, String), Vec<usize>>::new();
    let protected = config
        .style
        .as_ref()
        .and_then(|style| style.sheet.as_ref())
        .map(|sheet| bookforge_core::style::effective_wordplay_and_allusions(sheet, section))
        .unwrap_or_default();
    let allowed = config
        .style
        .as_ref()
        .and_then(|style| style.sheet.as_ref())
        .map(|s| bookforge_core::style::effective_echo_exceptions(s, section))
        .unwrap_or_default();
    let voice = config
        .style
        .as_ref()
        .and_then(|s| s.sheet.as_ref())
        .map(|s| &s.voice);
    for (i, (kind, source, id, block)) in blocks.enumerate() {
        if !matches!(kind, "paragraph" | "quote")
            || config.glossary.guidance_by_segment.contains_key(id)
            || config.glossary.radar_hints_by_segment.contains_key(id)
        {
            continue;
        }
        let clean = strip_marker_tokens(source);
        let version = if matches!(
            config.prompt_version.as_str(),
            V2_BATCH
                | V2_SEGMENT
                | V2_LITE_BATCH
                | V2_LITE_SEGMENT
                | SENSE_BATCH
                | SENSE_SEGMENT
                | LITE_BATCH
                | LITE_SEGMENT
                | CONTEXT_BATCH
                | CONTEXT_SEGMENT
        ) && config
            .glossary
            .entries_by_segment
            .get(id)
            .is_some_and(|items| !items.is_empty())
        {
            LITERARY_BATCH
        } else {
            &config.prompt_version
        };
        let prior = (kind == "paragraph")
            .then(|| suggestions(clean.trim(), version))
            .flatten();
        let tree = voice.and_then(|v| v.possessor_blocks.get(block));
        let generic = prior.as_ref().is_some_and(|(rank, hint)| {
            *rank == 1
                && DECISIONS
                    .models
                    .get("poss_dep")
                    .is_some_and(|p| p.hint == *hint)
        });
        if let Some(advice) = tree
            && (generic || prior.is_none())
            && matches!(
                version,
                V2_BATCH | V2_SEGMENT | V2_LITE_BATCH | V2_LITE_SEGMENT
            )
            && clean.len() <= 4096
            && !protected
                .iter()
                .any(|card| clean.to_lowercase().contains(&card.source.to_lowercase()))
            && (allowed.is_empty()
                || !bookforge_ru_qa::literary::motifs::protected_opening(&clean, allowed))
        {
            groups
                .entry((1, advice.hint().to_owned()))
                .or_default()
                .push(i + 1);
            continue;
        }
        let candidate = prior.or_else(|| {
            (matches!(
                version,
                V2_BATCH | V2_SEGMENT | V2_LITE_BATCH | V2_LITE_SEGMENT
            ) && voice.is_some_and(|v| v.citation_blocks.contains(block))
                && clean.trim_start().starts_with(['“', '‘', '"'])
                && clean.len() <= 4096
                && !protected
                    .iter()
                    .any(|card| clean.to_lowercase().contains(&card.source.to_lowercase())))
            .then(|| {
                (
                    0,
                    "Если это цитата, сохрани «…» без диалогового тире.".to_owned(),
                )
            })
        });
        if let Some(key) = candidate
            && !(matches!(
                version,
                V2_BATCH | V2_SEGMENT | V2_LITE_BATCH | V2_LITE_SEGMENT
            ) && key.0 == 3
                && protected
                    .iter()
                    .any(|card| key.1.starts_with(&format!("«{}».", card.source))))
            && !(key.0 == 1
                && !allowed.is_empty()
                && conflicts_with_refrain(&clean, &key.1, allowed))
        {
            groups.entry(key).or_default().push(i + 1);
        }
    }
    let mut ranked: Vec<_> = groups.into_iter().collect();
    ranked.sort_by_key(|((priority, _), ids)| (std::cmp::Reverse((*priority, ids.len())), ids[0]));
    let mut note = HEADER.to_string();
    let mut appended = 0;
    for ((_, hint), ids) in ranked {
        let positions = ids
            .iter()
            .take(6)
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let line = format!("\n{positions}. {hint}");
        if note.len() + line.len() + 2 > cap {
            continue;
        }
        note.push_str(&line);
        appended += 1;
        if appended == 3 {
            break;
        }
    }
    if appended > 0 {
        if !extra.is_empty() {
            extra.push_str("\n\n");
        }
        extra.push_str(&note);
    }
    AdviceStats::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plan2_preserves_old_advice_and_prioritizes_semantic_scope() {
        let text = "She must not know him.";
        assert!(context_preview(text).unwrap().1.contains("догадка"));
        assert!(
            suggestions(text, V2_BATCH)
                .unwrap()
                .1
                .contains("отсутствие необходимости")
        );
        assert!(
            context_preview("You must not go.")
                .unwrap()
                .1
                .contains("запрет")
        );
        let hint = context_preview("Should the store in which he was shot make a difference?")
            .unwrap()
            .1;
        assert!(hint.contains("какой именно") && hint.contains("насмерть"));
        for version in [V2_BATCH, V2_LITE_BATCH, V2_SEGMENT, V2_LITE_SEGMENT] {
            assert_eq!(planner::base(&format!("{version}_plan1")), Some(version));
            assert_eq!(planner::base(&format!("{version}_plan2")), Some(version));
            assert!(planner::base(&format!("{version}_plan3")).is_none());
        }
    }

    #[test]
    fn sense_v2_protects_wordplay_and_prior_versions() {
        let play = "You dodged a bullet. A really lame bullet.";
        for version in [V2_BATCH, V2_SEGMENT, V2_LITE_BATCH, V2_LITE_SEGMENT] {
            assert!(
                suggestions(play, version)
                    .unwrap()
                    .1
                    .contains("Сохрани игру")
            );
            assert!(
                suggestions("He pulled my leg free.", version)
                    .unwrap()
                    .1
                    .contains("тянуть за ногу")
            );
            assert_eq!(
                suggestions("You must not burn bridges.", version)
                    .unwrap()
                    .0,
                4
            );
        }
        assert!(
            !suggestions(play, SENSE_BATCH)
                .unwrap()
                .1
                .contains("Сохрани игру")
        );
    }

    #[test]
    fn sense_versions_preserve_existing_jobs_and_manual_priority() {
        for (src, hint) in [
            ("He stood in the dark.", "Темнота"),
            ("They kept him in the dark.", "В неведении"),
            ("The green light flickered.", "огонёк"),
            ("They gave us the green light.", "добро"),
            ("He stood in the dark. They kept him in the dark.", "или"),
        ] {
            for version in [SENSE_BATCH, SENSE_SEGMENT, LITE_BATCH, LITE_SEGMENT] {
                assert!(suggestions(src, version).unwrap().1.contains(hint), "{src}");
            }
            assert!(
                suggestions(src, CONTEXT_BATCH).unwrap().1.contains("или")
                    || src.contains("green light")
            );
        }
        assert_eq!(
            suggestions("You must not keep me in the dark.", SENSE_BATCH)
                .unwrap()
                .0,
            4
        );
        assert!(
            context_preview("He stood in the <m1>dark</m1>.")
                .unwrap()
                .1
                .contains("Темнота")
        );
    }
    #[test]
    fn local_idioms_are_versioned_conditional_and_below_modality() {
        let s = "Last night the old man kicked the bucket.";
        for v in [CONTEXT_BATCH, CONTEXT_SEGMENT] {
            let (priority, hint) = suggestions(s, v).unwrap();
            assert_eq!(priority, 3);
            assert!(
                hint.contains("ведро") && hint.contains("kick the bucket") && hint.contains("ящик")
            );
            let dark = suggestions("He sat in the dark.", v).unwrap().1;
            assert!(dark.contains("темноте") && dark.contains("неведении"));
            assert_eq!(
                suggestions("You must not kick the bucket.", v).unwrap().0,
                4
            );
            assert!(suggestions("He kicked the buckets.", v).is_none());
        }
        for v in [LITERARY_BATCH, LITERARY_SEGMENT] {
            assert!(suggestions(s, v).is_none());
        }
    }
    #[test]
    fn embedded_patterns_require_complete_spans() {
        assert_eq!(
            MODEL.preview("He shook his head.").expression.unwrap().1,
            "покачать головой"
        );
        assert_eq!(
            MODEL.preview("I shook my head.").expression.unwrap().1,
            "покачать головой"
        );
        for s in [
            "He shook the head.",
            "She shook her. Head down.",
            "She shook her fist.",
            "He shook his headmaster.",
        ] {
            assert!(MODEL.preview(s).expression.is_none(), "{s}");
        }
        assert!(
            MODEL
                .preview("There was a small house on the hill.")
                .scores
                .contains_key("existential")
        );
        assert!(
            MODEL
                .preview("His fingers touched his face.")
                .scores
                .contains_key("poss_dep")
        );
        assert!(modal("You don’t have to do it.").is_some());
        assert!(modal("You must not do that.").is_some());
        assert!(modal("You must notice this.").is_none());
    }
    #[test]
    fn naturalness_keeps_old_job_prompts_and_modal_priority() {
        for older in [V1_BATCH, V1_SEGMENT] {
            assert!(suggestions("They shook hands.", older).is_none());
            assert!(
                suggestions("He made a decision.", older)
                    .unwrap()
                    .1
                    .contains("принять решение")
            );
        }
        assert!(
            suggestions("They shook hands.", BATCH)
                .unwrap()
                .1
                .contains("пожать")
        );
        let text = "They made a decision.";
        for version in [BATCH, SEGMENT] {
            assert!(
                suggestions(text, version)
                    .unwrap()
                    .1
                    .contains("принять решение")
            );
            assert_eq!(
                suggestions("We need not make a decision.", version)
                    .unwrap()
                    .0,
                4
            );
        }
        for old in [LEGACY_BATCH, LEGACY_SEGMENT] {
            assert!(suggestions(text, old).is_none_or(|(_, s)| !s.contains("принять решение")));
        }
    }

    #[test]
    fn structural_protection_is_versioned_and_yields_to_modal_meaning() {
        let en = "Gareth sips his tea. Gareth bites his biscuit. Gareth sips his tea.";
        for version in [LITERARY_BATCH, LITERARY_SEGMENT] {
            assert!(suggestions(en, version).unwrap().1.contains("возвращение"));
            assert_eq!(
                suggestions("I must not go. I must not go.", version)
                    .unwrap()
                    .0,
                4
            );
            assert!(suggestions("She had to see it. She just had to see it.", version).is_some());
        }
        assert!(suggestions(en, DECISION_BATCH).is_none_or(|(_, s)| !s.contains("возвращение")));
    }

    #[test]
    fn learned_openings_protect_repetition_but_not_meaning() {
        let text = "I knew I had to go, but I thought I could wait until I heard the bell.";
        let hint = suggestions(text, DECISION_BATCH).unwrap().1;
        let exceptions = ["en:i knew i had".to_owned()];
        assert!(conflicts_with_refrain(text, &hint, &exceptions));
        assert!(!conflicts_with_refrain(
            "I knew nothing.",
            &hint,
            &exceptions
        ));
        assert!(!conflicts_with_refrain(
            text,
            "Сохрани границу во времени и смысл отрицания.",
            &exceptions
        ));
    }

    #[test]
    fn decisions_use_distinct_prompts_and_keep_older_jobs() {
        let solo = "I knew I had to go, but I thought I could wait until I heard the bell.";
        let mixed = "I thought she was asleep and I knew she could hear me if I spoke.";
        for version in [DECISION_BATCH, DECISION_SEGMENT] {
            assert!(
                suggestions(solo, version)
                    .unwrap()
                    .1
                    .contains("акцент и ритм")
            );
            assert!(suggestions(mixed, version).unwrap().1.contains("смене лиц"));
            assert!(suggestions("I came. I saw. I conquered.", version).is_none());
            assert!(suggestions("He went away and she stayed home.", version).is_none());
            assert_eq!(
                suggestions("They shook hands.", version),
                suggestions("They shook hands.", BATCH)
            );
            assert_eq!(
                suggestions("I must not forget what I know.", version)
                    .unwrap()
                    .0,
                4
            );
        }
        for old in [
            LEGACY_BATCH,
            LEGACY_SEGMENT,
            V1_BATCH,
            V1_SEGMENT,
            BATCH,
            SEGMENT,
        ] {
            assert!(
                suggestions(mixed, old)
                    .unwrap()
                    .1
                    .contains("намеренный повтор")
            );
        }
    }

    #[test]
    fn source_language_precedence() {
        for tag in ["en", "EN-GB", "English", "eng"] {
            assert!(english(tag));
        }
        assert_eq!(explicit(Some("auto")), None);
        assert_eq!(
            prompt_version(true, Some("de"), Some("en"), "ru"),
            "batch_v5"
        );
        assert_eq!(prompt_version(false, None, None, "ru"), "v3");
        assert_eq!(prompt_version(true, Some("en"), None, "fr"), "batch_v5");
        assert_eq!(budget(0), 0);
        assert_eq!(budget(1), 0);
        assert_eq!(budget(2), 0);
        assert_eq!(budget(20000), 480);
    }
}
