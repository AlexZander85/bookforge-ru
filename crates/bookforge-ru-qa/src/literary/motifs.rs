use super::{speakers::Turn, warning};
use crate::{MorphEngine, MqmDimension, RuQaFinding};
use bookforge_core::marker::strip_marker_tokens;
use bookforge_core::style::{StyleSheet, effective_wordplay_and_allusions};
use std::collections::BTreeMap;

fn sentences(text: &str) -> impl Iterator<Item = &str> {
    text.split(['.', '!', '?', '…', '\n'])
        .filter(|s| s.contains(char::is_alphabetic))
}

fn source_key<'a>(sentence: &str, exceptions: &'a [String]) -> Option<&'a str> {
    let words = sentence
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| !w.is_empty())
        .take(6)
        .collect::<Vec<_>>();
    exceptions
        .iter()
        .filter_map(|s| s.strip_prefix("en:"))
        .find(|key| {
            let n = key.split_whitespace().count();
            (3..=6).contains(&n)
                && n <= words.len()
                && key
                    .split_whitespace()
                    .zip(&words)
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
        })
}

pub fn protected_opening(source: &str, exceptions: &[String]) -> bool {
    exceptions.iter().any(|s| s.starts_with("en:"))
        && sentences(source).any(|s| source_key(s, exceptions).is_some())
}

fn prefix_words((start, sentence): (usize, &str)) -> Vec<(usize, &str)> {
    let mut offset = 0;
    sentence
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .take(6)
        .map(|w| {
            let at = offset + sentence[offset..].find(w).expect("word in sentence");
            offset = at + w.len();
            (start + at, w)
        })
        .collect()
}

// Require a matching English opening and a literal repeated Russian prefix at the same positions.
pub(crate) fn mirrored_positions(
    source: &str,
    target: &str,
    exceptions: &[String],
) -> Vec<(usize, usize)> {
    if !source.contains(['.', '!', '?', '…', '\n']) {
        return Vec::new();
    }
    let lines = sentences(source).collect::<Vec<_>>();
    if lines.len() < 2 {
        return Vec::new();
    }
    let en = lines
        .iter()
        .map(|s| source_key(s, exceptions))
        .collect::<Vec<_>>();
    let prose = !source.contains(['“', '”', '‘', '«', '»', '"', '\n']);
    let keys = lines
        .iter()
        .map(|s| {
            s.split(|c: char| !c.is_alphabetic())
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut cursor = 0;
    let ru = sentences(target)
        .map(|sentence| {
            let start = cursor + target[cursor..].find(sentence).expect("sentence in target");
            cursor = start + sentence.len();
            (start, sentence)
        })
        .collect::<Vec<_>>();
    if en.len() != ru.len() {
        return Vec::new();
    }
    let mut protected = Vec::new();
    for (i, pair) in en.windows(2).enumerate() {
        if prose && super::parallel::repeated(&keys[i], &keys[i + 1], true) {
            let tail = |idx: usize| {
                let (base, text) = ru[idx];
                crate::morph_qa::WORD_TOKEN_RE
                    .find_iter(text)
                    .map(|w| (base + w.start(), w.as_str().to_lowercase()))
                    .collect::<Vec<_>>()
            };
            let suffix = tail(i)
                .into_iter()
                .rev()
                .zip(tail(i + 1).into_iter().rev())
                .take_while(|(a, b)| a.1 == b.1)
                .take(6)
                .map(|(a, b)| (a.0, b.0))
                .collect::<Vec<_>>();
            if suffix.len() >= 2 {
                protected.extend(suffix);
            }
        }
        let opening = prose && super::parallel::repeated(&keys[i], &keys[i + 1], false);
        if !opening && (pair[0].is_none() || pair[0] != pair[1]) {
            continue;
        }
        let same = prefix_words(ru[i])
            .into_iter()
            .zip(prefix_words(ru[i + 1]))
            .take_while(|(a, b)| a.1.to_lowercase() == b.1.to_lowercase())
            .map(|(a, b)| (a.0, b.0))
            .collect::<Vec<_>>();
        if same.len() >= 2 {
            protected.extend(same);
        }
    }
    protected.sort_unstable();
    protected.dedup();
    protected
}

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

pub fn mirrored_block_echo(
    sources: [&str; 3],
    targets: [&str; 3],
    exceptions: &[String],
    lemma: &str,
    morph: &MorphEngine,
) -> bool {
    if !exceptions.iter().any(|s| s.starts_with("en:")) {
        return false;
    }
    let keys = sources.map(|s| {
        sentences(s)
            .next()
            .and_then(|line| source_key(line, exceptions))
    });
    if keys[0].is_none() || keys[0] != keys[1] || keys[0] != keys[2] {
        return false;
    }
    let words = targets.map(|s| {
        let line = sentences(s).next().unwrap_or_default();
        prefix_words((0, line))
            .into_iter()
            .map(|(_, w)| w.to_lowercase())
            .collect::<Vec<_>>()
    });
    let mut prefix = Vec::new();
    for (i, w) in words[0].iter().enumerate() {
        if words[1].get(i) != Some(w) || words[2].get(i) != Some(w) {
            break;
        }
        prefix.push(w.as_str());
    }
    prefix.len() >= 2
        && morph
            .ru_lemmas(&prefix.join(" "))
            .iter()
            .any(|w| w.replace('ё', "е") == lemma)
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
    fn matching_ending_only_protects_that_span() {
        let s = "She came for the last time. He left for the last time.";
        let t = "Она пришла в последний раз. Он ушёл в последний раз.";
        let pairs = mirrored_positions(s, t, &[]);
        assert_eq!(pairs.len(), 3);
        assert!(
            pairs
                .iter()
                .any(|&(a, b)| t[a..].starts_with("последний") && t[b..].starts_with("последний"))
        );
        assert!(mirrored_positions("She came. He left.", t, &[]).is_empty());
    }
    #[test]
    fn english_refrains_respect_boundaries_and_sentence_alignment() {
        let exceptions = ["en:i remember how".to_owned()];
        assert!(protected_opening("“I remember how it felt.”", &exceptions));
        assert!(!protected_opening("I remember howling.", &exceptions));
        assert!(!protected_opening(
            "I remember how.",
            &["i remember how".to_owned()]
        ));
        assert!(
            mirrored_positions(
                "I remember how. I remember how.",
                "Я помню только это.",
                &exceptions
            )
            .is_empty()
        );
        assert!(
            mirrored_positions(
                "I remember how. You remember how.",
                "Я помню лес. Я помню дом.",
                &exceptions
            )
            .is_empty()
        );
    }

    #[test]
    fn adjacent_blocks_protect_only_the_shared_prefix() {
        let m = MorphEngine::bundled().unwrap();
        let en = [
            "I remember how we met.",
            "I remember how it felt.",
            "I remember how it ended.",
        ];
        let ru = [
            "Я помню встречу.",
            "Я помню тишину.",
            "Я помню расставание.",
        ];
        let allowed = ["en:i remember how".to_owned()];
        assert!(mirrored_block_echo(en, ru, &allowed, "помнить", &m));
        assert!(!mirrored_block_echo(en, ru, &allowed, "встреча", &m));
        assert!(!mirrored_block_echo(en, ru, &[], "помнить", &m));
    }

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
