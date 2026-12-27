//! Structural echoes. A POS match alone is insufficient to protect a passage.
use crate::{MorphEngine, morph_qa::WORD_TOKEN_RE};
use bookforge_core::marker::strip_marker_tokens;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pattern {
    Opening,
    Ending,
    Return,
    Symmetry,
}

impl Pattern {
    pub fn advice(self) -> &'static str {
        match self {
            Self::Opening => "Сохрани повтор в начале соседних фраз.",
            Self::Ending => "Сохрани повтор в конце соседних фраз.",
            Self::Return => "Сохрани возвращение к первой фразе после второй.",
            Self::Symmetry => "Сохрани параллельное построение фраз и смысловой контраст.",
        }
    }
}

fn words(text: &str) -> Vec<String> {
    WORD_TOKEN_RE
        .find_iter(text)
        .map(|w| w.as_str().to_lowercase().replace('ё', "е"))
        .collect()
}

fn similarity(a: &[&str], b: &[&str]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut previous: Vec<_> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, y) in b.iter().enumerate() {
            row.push(
                (previous[j] + usize::from(x != y))
                    .min(row[j] + 1)
                    .min(previous[j + 1] + 1),
            );
        }
        previous = row;
    }
    1.0 - previous[b.len()] as f64 / a.len().max(b.len()) as f64
}

fn tags<'a>(sent: &[String], m: &'a MorphEngine) -> Vec<&'a str> {
    let d = m.en_dict();
    sent.iter()
        .map(|w| {
            d.analyze(w)
                .first()
                .and_then(|p| d.ud_tag(p.ud))
                .map_or("X", |t| t.pos())
        })
        .collect()
}

fn shape(a: &[String], b: &[String], m: &MorphEngine) -> bool {
    if !(3..=14).contains(&a.len()) || !(3..=14).contains(&b.len()) {
        return false;
    }
    let shared: std::collections::BTreeSet<_> = a.iter().filter(|w| b.contains(w)).collect();
    if shared.len() < 2 || !shared.iter().any(|w| w.chars().count() >= 3) {
        return false;
    }
    let x = tags(a, m);
    let y = tags(b, m);
    x.iter().chain(&y).filter(|&&t| t == "X").count() <= 1 && similarity(&x, &y) >= 0.72
}

fn edge(a: &[String], b: &[String], end: bool) -> usize {
    if end {
        a.iter()
            .rev()
            .zip(b.iter().rev())
            .take_while(|(x, y)| x == y)
            .count()
    } else {
        a.iter().zip(b).take_while(|(x, y)| x == y).count()
    }
}

pub(super) fn repeated(a: &[String], b: &[String], end: bool) -> bool {
    let n = edge(a, b, end);
    let slice = if end { &a[a.len() - n..] } else { &a[..n] };
    n >= 3 && slice.iter().filter(|s| s.chars().count() > 1).count() >= 2
}

fn witnesses(text: &str, m: &MorphEngine) -> Vec<(usize, Pattern)> {
    let s = m.split_sentences_en(&strip_marker_tokens(text));
    let tokens: Vec<_> = s.iter().map(|v| words(v)).collect();
    let mut out = Vec::new();
    for (i, pair) in tokens.windows(2).enumerate() {
        let (a, b) = (&pair[0], &pair[1]);
        if a.len().min(b.len()) < 2 || a.len().max(b.len()) > 48 {
            continue;
        }
        if tokens.get(i + 2) == Some(a) && a != b {
            out.push((i, Pattern::Return));
        } else if repeated(a, b, true) && a != b {
            out.push((i, Pattern::Ending));
        } else if repeated(a, b, false) {
            out.push((i, Pattern::Opening));
        } else if shape(a, b, m) {
            out.push((i, Pattern::Symmetry));
        }
    }
    out
}

pub fn detect(text: &str, m: &MorphEngine) -> Option<Pattern> {
    if text.contains(['“', '”', '«', '»', '"', '‘', '\n']) {
        return None;
    }
    witnesses(text, m)
        .into_iter()
        .map(|(_, p)| p)
        .max_by_key(|p| match p {
            Pattern::Return => 3,
            Pattern::Ending => 2,
            Pattern::Opening => 1,
            Pattern::Symmetry => 0,
        })
}

fn preserved(s: &[Vec<String>], i: usize, kind: Pattern) -> bool {
    let Some([a, b]) = s.get(i..i + 2) else {
        return false;
    };
    match kind {
        Pattern::Return => a.len() >= 2 && a != b && s.get(i + 2) == Some(a),
        Pattern::Opening => edge(a, b, false) >= 2,
        Pattern::Ending => edge(a, b, true) >= 2,
        Pattern::Symmetry => edge(a, b, true) >= 3 || edge(a, b, false) >= 3,
    }
}

pub fn lost(source: &str, before: &str, after: &str, m: &MorphEngine) -> bool {
    if source.contains(['“', '”', '«', '»', '"', '‘', '\n']) {
        return false;
    }
    let src = strip_marker_tokens(source);
    let patterns = witnesses(&src, m);
    if patterns.is_empty() {
        return false;
    }
    let parse = |text: &str| {
        m.split_sentences_ru(&strip_marker_tokens(text))
            .iter()
            .map(|s| words(s))
            .collect::<Vec<_>>()
    };
    let old = parse(before);
    if old.len() != m.count_sentences_en(&src) {
        return false;
    }
    let new = parse(after);
    patterns.into_iter().any(|(i, k)| {
        preserved(&old, i, k)
            && !preserved(&new, i, k)
            && (new.len() == old.len()
                || new.len() < old.len() && !(0..new.len()).any(|j| preserved(&new, j, k)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_pos_similarity() {
        assert_eq!(similarity(&[], &[]), 0.0);
        assert_eq!(similarity(&["A"], &["A"]), 1.0);
        assert_eq!(similarity(&["A", "B"], &["B", "A"]), 0.0);
        assert_eq!(
            similarity(&["A", "B", "C", "D"], &["A", "X", "C", "D"]),
            0.75
        );
    }
    #[test]
    fn independent_lexical_evidence_and_boundaries() {
        let m = MorphEngine::bundled().unwrap();
        assert_eq!(
            detect("I remember how she came. I remember how she left.", &m),
            Some(Pattern::Opening)
        );
        assert_eq!(
            detect(
                "He came for the last time. She smiled for the last time.",
                &m
            ),
            Some(Pattern::Ending)
        );
        assert_eq!(
            detect(
                "Gareth sips his tea. Gareth bites his biscuit. Gareth sips his tea.",
                &m
            ),
            Some(Pattern::Return)
        );
        assert_eq!(
            detect("Michael had lied to me. Alex had lied to me.", &m),
            Some(Pattern::Ending)
        );
        assert_eq!(
            detect("He washed his coat. He burned his hat.", &m),
            Some(Pattern::Symmetry)
        );
        for text in [
            "",
            "Rain.",
            "She opened the gate. He crossed the yard.",
            "“I miss the snow.” “I miss the snow.”",
            "I miss the snow.\nI miss the snow.",
        ] {
            assert_eq!(detect(text, &m), None, "{text}");
        }
    }
    #[test]
    fn hold_only_an_echo_that_was_present() {
        let m = MorphEngine::bundled().unwrap();
        let en = "She went home for good. He stayed here for good.";
        let old = "Она ушла домой навсегда. Он остался здесь навсегда.";
        assert!(!lost(
            en,
            old,
            "Она уехала домой навсегда. Он остался здесь навсегда.",
            &m
        ));
        let en = "She went away for the last time. He came back for the last time.";
        let old = "Она ушла в последний раз. Он вернулся в последний раз.";
        assert!(lost(
            en,
            old,
            "Она ушла в последний раз. Он вернулся навсегда.",
            &m
        ));
        assert!(!lost(
            en,
            "Она ушла. Он вернулся.",
            "Она уехала. Он вернулся.",
            &m
        ));
    }
}
