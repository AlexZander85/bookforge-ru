use super::DraftAdvice;
use crate::TranslationRunConfig;
use bookforge_core::{PromptVersion, marker::strip_marker_tokens};
use std::collections::BTreeMap;
use std::sync::LazyLock;

const LEGACY_BATCH: &str = "batch_v5_enru_846bcab3";
const LEGACY_SEGMENT: &str = "v3_enru_846bcab3";
const V1_BATCH: &str = "batch_v5_enru_846bcab3_n9ee7402c";
const V1_SEGMENT: &str = "v3_enru_846bcab3_n9ee7402c";
const BATCH: &str = "batch_v5_enru_846bcab3_n8ef57352";
const SEGMENT: &str = "v3_enru_846bcab3_n8ef57352";
const DECISION_BATCH: &str = "batch_v5_enru_3a3d92db_n8ef57352";
const DECISION_SEGMENT: &str = "v3_enru_3a3d92db_n8ef57352";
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

/// Persist the choice before computing the cache namespace. Resume uses that same version.
pub fn prompt_version(
    batch: bool,
    source: Option<&str>,
    metadata: Option<&str>,
    target: &str,
) -> &'static str {
    let enabled = crate::is_russian_target(target)
        && explicit(source).or(metadata).is_some_and(english)
        && std::env::var("BOOKFORGE_DRAFT_ADVICE").as_deref() != Ok("0");
    match (batch, enabled) {
        (true, true) => DECISION_BATCH,
        (false, true) => DECISION_SEGMENT,
        (true, false) => PromptVersion::BatchV5.as_str(),
        (false, false) => PromptVersion::V3.as_str(),
    }
}

fn enabled(config: &TranslationRunConfig) -> bool {
    matches!(
        config.prompt_version.as_str(),
        DECISION_BATCH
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
    if let Some(hint) = modal(text) {
        return Some((4, hint.into()));
    }
    let collocation = match version {
        DECISION_BATCH | DECISION_SEGMENT | BATCH | SEGMENT => {
            bookforge_ru_qa::literary::naturalness::draft_phrase(text)
        }
        V1_BATCH | V1_SEGMENT => bookforge_ru_qa::literary::naturalness::legacy_draft_phrase(text),
        _ => None,
    };
    if let Some(phrase) = collocation {
        return Some((3, format!("Возможный оборот «{phrase}».")));
    }
    let active = if matches!(version, DECISION_BATCH | DECISION_SEGMENT) {
        &DECISIONS
    } else {
        &MODEL
    };
    let preview = active.analyze(text, true);
    if let Some((en, ru)) = preview.expression {
        let priority = if en.contains('*') || en.split_whitespace().count() >= 3 {
            3
        } else {
            2
        };
        return Some((priority, format!("{} → {ru}", en.replace(" * ", " … "))));
    }
    preview.hint.map(|s| (1, s.to_string()))
}

pub(crate) fn append_notes<'a>(
    extra: &mut String,
    config: &TranslationRunConfig,
    blocks: impl Iterator<Item = (&'a str, &'a str, &'a str)> + Clone,
) {
    if !enabled(config) {
        return;
    }
    let cap = budget(blocks.clone().map(|(_, text, _)| text.len()).sum());
    if cap == 0 {
        return;
    }
    let mut groups = BTreeMap::<(u8, String), Vec<usize>>::new();
    for (i, (kind, source, id)) in blocks.enumerate() {
        if kind != "paragraph"
            || config.glossary.guidance_by_segment.contains_key(id)
            || config.glossary.radar_hints_by_segment.contains_key(id)
        {
            continue;
        }
        let clean = strip_marker_tokens(source);
        if let Some(key) = suggestions(clean.trim(), &config.prompt_version) {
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
}

#[cfg(test)]
mod tests {
    use super::*;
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
