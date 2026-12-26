use super::{speakers::Turn, warning};
use crate::{MorphEngine, MqmDimension, RuQaFinding};
use bookforge_core::marker::strip_marker_tokens;
use bookforge_core::style::{StyleSheet, effective_wordplay_and_allusions};
use std::collections::BTreeMap;

fn repeated(sentences: &[String]) -> usize {
    let mut previous = String::new();
    let mut best = 0;
    let mut count = 0;
    for sentence in sentences {
        let phrase = sentence
            .split(|c: char| !c.is_alphabetic())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
            .join(" ");
        count = if !phrase.is_empty() && phrase == previous {
            count + 1
        } else {
            1
        };
        previous = phrase;
        best = best.max(count);
    }
    best
}

pub fn refrain(source: &str, target: &str, m: &MorphEngine) -> Option<(usize, usize)> {
    let n = repeated(&m.split_sentences_en(source));
    (n >= 3).then(|| (n, repeated(&m.split_sentences_ru(target))))
}

#[derive(Default)]
struct Chain {
    matched: Option<usize>,
    missing: Vec<usize>,
}

fn present(tokens: &[String], phrase: &[String]) -> bool {
    !phrase.is_empty() && tokens.windows(phrase.len()).any(|window| window == phrase)
}

pub fn trace(turns: &[Turn<'_>], style: &StyleSheet, m: &MorphEngine) -> Vec<(usize, RuQaFinding)> {
    let mut chains: BTreeMap<(String, String), Chain> = BTreeMap::new();
    for (i, t) in turns.iter().enumerate() {
        let cards = effective_wordplay_and_allusions(style, t.section);
        if cards.is_empty() || t.source.trim().is_empty() || t.target.trim().is_empty() {
            continue;
        }
        let en = m.en_lemmas(&strip_marker_tokens(t.source));
        let ru = m.ru_lemmas(&strip_marker_tokens(t.target));
        for card in cards {
            let Some(guide) = card
                .ru_guidance
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.split_whitespace().count() <= 6)
            else {
                continue;
            };
            if !present(&en, &m.en_lemmas(&card.source)) {
                continue;
            }
            let key = (card.source.trim().to_lowercase(), guide.to_lowercase());
            let chain = chains.entry(key).or_default();
            if guide
                .split(['|', '/'])
                .any(|s| present(&ru, &m.ru_lemmas(s)))
            {
                chain.matched.get_or_insert(i);
            } else if chain.missing.last() != Some(&i) {
                chain.missing.push(i);
            }
        }
    }
    let mut findings = Vec::new();
    for ((source, guide), chain) in chains {
        // A gloss may be an instruction rather than a literal translation. Require an attested use.
        let Some(reference) = chain.matched else {
            continue;
        };
        for i in chain.missing {
            let mut f = warning(
                "MOTIF-DRIFT",
                format!(
                    "Возможная потеря отсылки «{source}». Сравните с «{guide}» в блоке {} ({})",
                    reference + 1,
                    turns[reference].section
                ),
                turns[i].target,
            );
            f.dimension = MqmDimension::Style;
            findings.push((i, f));
        }
    }
    findings.sort_by_key(|(i, _)| *i);
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookforge_core::style::{WordplayAllusion, built_in_style_for_target};
    #[test]
    fn refrain_preserves_intended_rhythm() {
        let m = MorphEngine::bundled().unwrap();
        let en = "He waited. He waited. He waited. He waited.";
        assert_eq!(
            refrain(en, "Он ждал. Он ждал. Он ждал. Он ждал.", &m),
            Some((4, 4))
        );
        assert_eq!(refrain(en, "Он долго ждал.", &m), Some((4, 1)));
        assert_eq!(
            refrain("He waited. She ran.", "Он ждал. Она бежала.", &m),
            None
        );
    }
    #[test]
    fn cross_chapter_links_require_evidence() {
        let mut style = built_in_style_for_target("ru").unwrap();
        style.wordplay_and_allusions = vec![WordplayAllusion {
            source: "silver key".into(),
            ru_guidance: Some("серебряный ключ".into()),
            kind: None,
        }];
        let turns = [
            Turn {
                section: "1",
                source: "The silver key.",
                target: "Отмычка.",
                narrator: None,
            },
            Turn {
                section: "2",
                source: "No key.",
                target: "Ничего.",
                narrator: None,
            },
            Turn {
                section: "3",
                source: "With the silver key.",
                target: "С серебряным ключом.",
                narrator: None,
            },
        ];
        let m = MorphEngine::bundled().unwrap();
        assert!(trace(&turns[..2], &style, &m).is_empty());
        let issues = trace(&turns, &style, &m);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].0, 0);
        assert!(issues[0].1.message.contains("блоке 3"));
    }
}
