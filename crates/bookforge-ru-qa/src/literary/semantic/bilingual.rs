use super::lexicon::Ratings;
use super::{scenes::Passage, terms::tokenize};
use crate::{MorphEngine, morph_qa::WORD_TOKEN_RE};
use serde::Serialize;
use std::{collections::HashMap, sync::LazyLock};

const INDEX: [usize; 4] = [3, 4, 0, 1];
type Scores = [Option<f64>; 4];

#[derive(serde::Deserialize)]
struct Model {
    beta: [[f64; 2]; 4],
    limits: [f64; 4],
    minimum: usize,
    words: HashMap<String, Scores>,
}

static MODEL: LazyLock<Model> = LazyLock::new(|| {
    serde_json::from_reader(flate2::read::GzDecoder::new(
        &include_bytes!("../../../data/semantic/bilingual.json.gz")[..],
    ))
    .expect("validated bilingual table")
});

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Forecast {
    pub concreteness: Option<f64>,
    pub imageability: Option<f64>,
    pub valence: Option<f64>,
    pub arousal: Option<f64>,
}

impl From<Scores> for Forecast {
    fn from([concreteness, imageability, valence, arousal]: Scores) -> Self {
        Self {
            concreteness,
            imageability,
            valence,
            arousal,
        }
    }
}

impl Forecast {
    fn values(self) -> Scores {
        [
            self.concreteness,
            self.imageability,
            self.valence,
            self.arousal,
        ]
    }

    pub(super) fn from_source(p: &super::Profile) -> Self {
        let source = [p.concreteness, p.imageability, p.valence, p.arousal];
        Self::from(std::array::from_fn(|i| {
            if p.support[INDEX[i]] < MODEL.minimum {
                return None;
            }
            let [intercept, slope] = MODEL.beta[i];
            Some((intercept + slope * source[i]?).clamp(if i == 2 { -1. } else { 0. }, 1.))
        }))
    }
}

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub predicted: Forecast,
    pub measured: Forecast,
    pub en_support: [usize; 4],
    pub ru_support: [usize; 4],
    pub review: Option<&'static str>,
}

#[derive(Default)]
pub(crate) struct Pair {
    source: Ratings,
    sum: [f64; 4],
    count: [usize; 4],
}
impl Pair {
    pub(crate) fn add(&mut self, en: &[String], ru: &[String], m: &MorphEngine) {
        let mut p = Passage::default();
        for s in en {
            p.add(&tokenize(s, m));
        }
        self.source.add(p.ratings);
        for s in ru {
            russian(s, m, |word, negated| self.observe(word, negated));
        }
    }

    fn observe(&mut self, word: &str, negated: bool) {
        let Some(values) = MODEL.words.get(word) else {
            return;
        };
        for (i, value) in values.iter().enumerate() {
            let Some(v) = value else {
                continue;
            };
            if negated && i >= 2 {
                continue;
            }
            self.count[i] += 1;
            self.sum[i] += v;
        }
    }

    pub(crate) fn compare(&self) -> Comparison {
        let p = self.source.profile();
        let en_support = INDEX.map(|i| p.support[i]);
        let predicted = Forecast::from_source(&p);
        let measured = Forecast::from(std::array::from_fn(|i| {
            (self.count[i] >= MODEL.minimum).then(|| self.sum[i] / self.count[i] as f64)
        }));
        let review = review(predicted, measured, en_support, self.count);
        Comparison {
            predicted,
            measured,
            en_support,
            ru_support: self.count,
            review,
        }
    }
}

fn review(
    expected: Forecast,
    observed: Forecast,
    en: [usize; 4],
    ru: [usize; 4],
) -> Option<&'static str> {
    let a = expected.values();
    let b = observed.values();
    let deviation = |i: usize| {
        if en[i] < 32 || ru[i] < 24 {
            return None;
        }
        Some((b[i]? - a[i]?) / MODEL.limits[i])
    };
    if let (Some(c), Some(img)) = (deviation(0), deviation(1))
        && c * img > 0.
        && c.abs().min(img.abs()) > 0.70
        && c.abs().max(img.abs()) > 1.
    {
        return Some(if c < 0. {
            "Проверьте, не исчезли ли предметные детали и образы."
        } else {
            "Проверьте, не добавлены ли отсутствующие в оригинале детали."
        });
    }
    if let (Some(v), Some(ar)) = (deviation(2), deviation(3))
        && v.abs().min(ar.abs()) > 0.70
        && v.abs().max(ar.abs()) > 1.
    {
        return Some("Сверьте эмоциональную окраску, отрицание и иронию с оригиналом.");
    }
    None
}

#[derive(Debug, Clone, Serialize)]
pub struct Shift {
    pub cue: &'static str,
    pub strength: f64,
}

pub(super) fn shift(part: &super::Profile, whole: &super::Profile) -> Option<Shift> {
    let a = Forecast::from_source(part).values();
    let b = Forecast::from_source(whole).values();
    let delta = |i: usize| {
        let k = INDEX[i];
        if part.support[k] < 75 || whole.support[k].saturating_sub(part.support[k]) < 150 {
            return None;
        }
        Some((a[i]? - b[i]?) / MODEL.limits[i])
    };
    let mut choice = None;
    if let (Some(c), Some(im)) = (delta(0), delta(1))
        && c.min(im) >= 0.35
    {
        choice = Some(Shift {
            cue: "Сохрани предметные детали и образы",
            strength: c.min(im),
        });
    }
    if let (Some(v), Some(ar)) = (delta(2), delta(3)) {
        let strength = v.abs().min(ar.abs());
        if strength >= 0.35 && choice.as_ref().is_none_or(|s| strength > s.strength) {
            choice = Some(Shift {
                cue: "Сохрани смену тона без усиления",
                strength,
            });
        }
    }
    choice
}

fn russian(sentence: &str, m: &MorphEngine, mut visit: impl FnMut(&str, bool)) {
    let d = m.ru_dict();
    let mut scope = 0_u8;
    for token in WORD_TOKEN_RE.find_iter(sentence) {
        let word = token.as_str().to_lowercase();
        if matches!(word.as_str(), "а" | "но" | "зато" | "однако") {
            scope = 0;
        }
        if matches!(
            word.as_str(),
            "не" | "ни" | "нет" | "без" | "никогда" | "ничуть"
        ) {
            scope = 3;
            continue;
        }
        let negated = scope > 0;
        scope = scope.saturating_sub(1);
        if !word.starts_with(|c: char| matches!(c, 'а'..='я' | 'ё')) {
            continue;
        }
        let Some(a) = d.analyze(&word).into_iter().next() else {
            continue;
        };
        if d.ud_tag(a.ud)
            .is_some_and(|tag| matches!(tag.pos(), "NOUN" | "VERB" | "ADJ" | "ADV"))
            && a.lemma.chars().count() >= 3
        {
            visit(&a.lemma.to_lowercase().replace('ё', "е"), negated);
        }
    }
}

#[derive(Serialize)]
pub struct Features {
    en: Vec<String>,
    ru: Vec<(String, bool)>,
    sum: [f64; 4],
    count: [usize; 4],
}

pub fn features(en: &str, ru: &str, m: &MorphEngine) -> Features {
    let mut passage = Passage::default();
    let mut words = Vec::new();
    for s in m.split_sentences_en(en) {
        let ts = tokenize(&s, m);
        passage.add(&ts);
        words.extend(
            ts.into_iter()
                .filter(|t| matches!(t.pos, "NOUN" | "ADJ" | "VERB" | "ADV"))
                .map(|t| t.lemma),
        );
    }
    let p = passage.ratings.profile();
    let count = INDEX.map(|i| p.support[i]);
    let sum = std::array::from_fn(|i| {
        passage.ratings.mean(INDEX[i]).unwrap_or_default() * count[i] as f64
    });
    let mut tokens = Vec::new();
    for s in m.split_sentences_ru(ru) {
        russian(&s, m, |word, neg| tokens.push((word.to_owned(), neg)));
    }
    Features {
        en: words,
        ru: tokens,
        sum,
        count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn abstains_without_evidence_and_requires_two_axes() {
        let mut p = Pair::default();
        assert!(p.compare().predicted.concreteness.is_none());
        for _ in 0..MODEL.minimum - 1 {
            p.observe("дверь", false);
        }
        assert!(p.compare().measured.concreteness.is_none());
        p.observe("дверь", true);
        assert!(p.compare().measured.concreteness.unwrap() > 0.8);
        assert!(p.compare().measured.valence.is_none());
        let a = Forecast::from([Some(0.8), Some(0.8), Some(0.), Some(0.4)]);
        let b = Forecast::from([Some(0.4), Some(0.5), Some(0.), Some(0.4)]);
        assert!(review(a, b, [32; 4], [23; 4]).is_none());
        assert!(review(a, b, [32; 4], [24; 4]).unwrap().contains("исчезли"));
        assert!(
            review(b, a, [32; 4], [24; 4])
                .unwrap()
                .contains("добавлены")
        );
        let one = Forecast {
            imageability: None,
            ..b
        };
        assert!(review(a, one, [50; 4], [50; 4]).is_none());
    }
    #[test]
    fn projected_lexicon_preserves_obvious_contrasts() {
        assert_eq!(MODEL.words.len(), 6725);
        assert!(!MODEL.words.contains_key("аартс"));
        assert!(!MODEL.words.contains_key("абенть"));
        for (positive, negative, axis) in [
            ("дверь", "мнение", 0),
            ("яблоко", "мысль", 1),
            ("счастье", "ненависть", 2),
            ("страх", "стол", 3),
        ] {
            assert!(MODEL.words[positive][axis].unwrap() > MODEL.words[negative][axis].unwrap());
        }
        assert!(MODEL.beta.iter().all(|v| v[1] > 0.));
        assert!(MODEL.limits.iter().all(|x| *x > 0.));
    }
    #[test]
    fn paired_negation_and_unknowns() {
        let m = MorphEngine::bundled().unwrap();
        let empty = features("...", "!!!", &m);
        assert!(empty.ru.is_empty() && empty.count == [0; 4]);
        let f = features("Not happy. Happy.", "Не радость, но страх. Радость.", &m);
        assert_eq!(f.count[2], 1);
        assert!(
            f.ru.contains(&("радость".into(), true)) && f.ru.contains(&("радость".into(), false))
        );
        assert!(f.ru.contains(&("страх".into(), false)));
    }
}
