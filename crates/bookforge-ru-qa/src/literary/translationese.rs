//! Advisory classifier for stiff Russian prose. Its score is not a probability of mistranslation.
use crate::{MorphEngine, morph_qa::CYR_WORD_TOKEN};
use bookforge_core::marker::strip_marker_tokens;
use regex::Regex;
use std::collections::HashSet;
use std::sync::{LazyLock, OnceLock};

pub const TRAINING: &str = include_str!("../../data/translationese-train.tsv");
pub const MIN_WORDS: usize = 12;
pub const ALERT: f64 = 0.88;
const N: usize = 10;
const LABELS: [&str; N] = [
    "отглагольные существительные",
    "цепочки родительного падежа",
    "пассивные конструкции",
    "притяжательные местоимения",
    "личные местоимения",
    "относительные обороты",
    "канцелярские связки",
    "доля глаголов",
    "доля существительных",
    "составные сказуемые",
];
type Features = [f64; N];

static CONNECTIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?iu)\b(?:в (?:процессе|целях|отношении|течение|результате|связи с)|на протяжении|на (?:регулярной|ежедневной) основе|в (?:данный|настоящий) момент|(?:тот|того|тем|то) факт\w*|по причине|с целью|в рамках|в качестве|таким образом|при помощи)\b"
).unwrap()
});

fn features(text: &str, morph: &MorphEngine) -> Option<Features> {
    let text = strip_marker_tokens(text);
    let count = CYR_WORD_TOKEN.find_iter(&text).count();
    if count < MIN_WORDS || count * 2 < text.split_whitespace().count() {
        return None;
    }
    let mut x = [0.0; N];
    let mut last_genitive = false;
    let dict = morph.ru_dict();
    for token in CYR_WORD_TOKEN.find_iter(&text) {
        let word = token.as_str().to_lowercase();
        let parses = dict.analyze(&word);
        let top = parses.first();
        let tag = top.and_then(|p| dict.ud_tag(p.ud));
        let lemma = top.map_or(word.as_str(), |p| p.lemma.as_str());
        let pos = tag.map_or("", |t| t.pos());
        let noun = pos == "NOUN";
        let genitive = noun && tag.and_then(|t| t.feat("Case")) == Some("Gen");
        let passive = tag.and_then(|t| t.feat("Voice")) == Some("Pass");
        let nominal = noun
            && ["ние", "тие", "ция", "ание", "ение"]
                .iter()
                .any(|s| lemma.ends_with(s));
        let possessive = matches!(lemma, "свой" | "мой" | "наш" | "твой" | "ваш")
            || matches!(word.as_str(), "его" | "её" | "ее" | "их");
        let personal = matches!(
            word.as_str(),
            "я" | "мы" | "он" | "она" | "они" | "ты" | "вы"
        );
        let weak = matches!(
            lemma,
            "являться"
                | "осуществлять"
                | "осуществить"
                | "производить"
                | "произвести"
                | "представлять"
                | "находиться"
                | "иметь"
        );
        for (f, active) in x.iter_mut().zip([
            nominal,
            last_genitive && genitive,
            passive,
            possessive,
            personal,
            lemma == "который",
            false,
            matches!(pos, "VERB" | "AUX"),
            noun,
            weak,
        ]) {
            *f += f64::from(u8::from(active));
        }
        last_genitive = genitive;
    }
    x[6] = CONNECTIVE.find_iter(&text).count() as f64;
    Some(x.map(|v| 100.0 * v / count as f64))
}

#[derive(Debug)]
pub struct Detector {
    center: Features,
    scale: Features,
    weights: Features,
    bias: f64,
}

#[derive(Debug)]
pub struct Assessment {
    pub score: f64,
    pub reasons: Vec<String>,
}

impl Assessment {
    pub fn flagged(&self) -> bool {
        self.score >= ALERT && self.reasons.len() >= 2
    }
}

pub fn pairs(tsv: &str) -> Result<Vec<(&str, &str)>, String> {
    let mut seen = HashSet::new();
    let mut pairs = Vec::new();
    for (i, line) in tsv.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let Some((a, b)) = line.split_once('\t') else {
            return Err(format!(
                "line {}: expected two tab-separated paragraphs",
                i + 1
            ));
        };
        let (a, b) = (a.trim(), b.trim());
        if a.is_empty() || b.is_empty() || b.contains('\t') || !seen.insert(a) || !seen.insert(b) {
            return Err(format!(
                "line {}: empty, repeated or malformed paragraph",
                i + 1
            ));
        }
        pairs.push((a, b));
    }
    Ok(pairs)
}

impl Detector {
    /// Each row contains an edited paragraph, then its stilted alternative.
    pub fn train(tsv: &str, morph: &MorphEngine) -> Result<Self, String> {
        let rows = pairs(tsv)?;
        if rows.len() < 8 {
            return Err("need at least eight independent pairs".into());
        }
        let mut data = Vec::with_capacity(rows.len() * 2);
        for (i, (a, b)) in rows.into_iter().enumerate() {
            for (s, y) in [(a, 0.0), (b, 1.0)] {
                let x = features(s, morph).ok_or_else(|| {
                    format!(
                        "pair {}: need {MIN_WORDS} Russian words per paragraph",
                        i + 1
                    )
                })?;
                data.push((x, y));
            }
        }
        let n = data.len() as f64;
        let center = std::array::from_fn(|i| data.iter().map(|(x, _)| x[i]).sum::<f64>() / n);
        let scale = std::array::from_fn(|i| {
            (data
                .iter()
                .map(|(x, _)| (x[i] - center[i]).powi(2))
                .sum::<f64>()
                / n)
                .sqrt()
                .max(0.5)
        });
        let mut model = Self {
            center,
            scale,
            weights: [0.; N],
            bias: 0.,
        };
        for (x, _) in &mut data {
            *x = model.standardize(*x);
        }
        for _ in 0..400 {
            let mut grad = [0.; N];
            let mut intercept = 0.;
            for (x, y) in &data {
                let err = model.predict(*x) - y;
                intercept += err;
                for (g, f) in grad.iter_mut().zip(x) {
                    *g += err * f;
                }
            }
            model.bias -= 0.15 * intercept / n;
            for (w, g) in model.weights.iter_mut().zip(grad) {
                *w -= 0.15 * (g / n + 0.05 * *w);
            }
        }
        Ok(model)
    }

    fn standardize(&self, x: Features) -> Features {
        std::array::from_fn(|i| ((x[i] - self.center[i]) / self.scale[i]).clamp(-4., 4.))
    }

    fn predict(&self, x: Features) -> f64 {
        let logit = self.bias + x.iter().zip(self.weights).map(|(a, b)| a * b).sum::<f64>();
        1. / (1. + (-logit).exp())
    }

    pub fn assess(&self, text: &str, morph: &MorphEngine) -> Option<Assessment> {
        let x = self.standardize(features(text, morph)?);
        let mut contributions: Vec<_> = (0..N)
            .filter_map(|i| {
                let effect = x[i] * self.weights[i];
                (effect > 0.25).then_some((effect, i))
            })
            .collect();
        contributions.sort_by(|a, b| b.0.total_cmp(&a.0));
        let reasons = contributions
            .iter()
            .take(3)
            .map(|(_, i)| format!("{} {}", LABELS[*i], if x[*i] > 0. { "↑" } else { "↓" }))
            .collect();
        Some(Assessment {
            score: self.predict(x),
            reasons,
        })
    }
}

pub fn bundled(morph: &MorphEngine) -> Result<&'static Detector, &'static str> {
    static MODEL: OnceLock<Result<Detector, String>> = OnceLock::new();
    MODEL
        .get_or_init(|| Detector::train(TRAINING, morph))
        .as_ref()
        .map_err(String::as_str)
}

pub const CODE: &str = "TRANSLATIONESE-RISK";

fn parallel(sentences: &[String]) -> bool {
    let opening = |s: &str| {
        s.split(|c: char| !c.is_alphabetic())
            .filter(|s| !s.is_empty())
            .take(2)
            .filter(|s| s.chars().count() >= 5)
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
    };
    sentences.windows(2).any(|p| {
        let next = opening(&p[1]);
        opening(&p[0]).iter().any(|w| next.contains(w))
    })
}

pub fn review(source: &str, target: &str, morph: &MorphEngine) -> Option<crate::RuQaFinding> {
    let prose = crate::strip_direct_speech(target);
    if prose.trim().is_empty() {
        return None;
    }
    let result = bundled(morph).ok()?.assess(&prose, morph)?;
    if !result.flagged()
        || (parallel(&morph.split_sentences_en(source))
            && parallel(&morph.split_sentences_ru(&prose)))
    {
        return None;
    }
    Some(crate::RuQaFinding {
        code: CODE.into(),
        dimension: crate::MqmDimension::Style,
        severity: crate::Severity::Hint,
        message: format!(
            "Проверьте естественность прозы. Индекс {:.2}. Признаки — {}",
            result.score,
            result.reasons.join(", ")
        ),
        snippet: prose.chars().take(120).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn advisory_only_and_respects_authorial_repetition() {
        let m = MorphEngine::bundled().unwrap();
        let ru = "История города на реке — история его возникновения. История города на холме — история его разрушения.";
        let en = "The history of the river town is a tale of creation. The history of the hill town is a tale of ruin.";
        assert!(bundled(&m).unwrap().assess(ru, &m).unwrap().flagged());
        assert!(parallel(&m.split_sentences_en(en)));
        assert!(review(en, ru, &m).is_none());
        let heavy = "В результате проведения проверки сотрудниками было осуществлено выявление нарушений порядка предоставления сведений о состоянии здания.";
        let note = review("The inspectors noticed omissions.", heavy, &m).unwrap();
        assert_eq!(note.severity, crate::Severity::Hint);
        assert_eq!(note.code, CODE);
        assert!(review("“Yes.”", &format!("— {heavy}"), &m).is_none());
    }

    #[test]
    fn rejects_bad_training_data_and_abstains_on_short_inputs() {
        let m = MorphEngine::bundled().unwrap();
        for bad in ["", "a\tb", "x\tx", "a\tb\tc", "a\tb\nc\ta", "bad"] {
            assert!(Detector::train(bad, &m).is_err());
        }
        let model = bundled(&m).unwrap();
        for s in [
            "",
            "— Да.",
            "Он ждал. Он ждал. Он ждал.",
            "This is a very long English sentence for which we should never get any risk score.",
        ] {
            assert!(model.assess(s, &m).is_none());
        }
    }

    #[test]
    fn held_out_pairs_have_no_training_overlap() {
        let m = MorphEngine::bundled().unwrap();
        let train: HashSet<_> = pairs(TRAINING)
            .unwrap()
            .into_iter()
            .flat_map(|(a, b)| [a, b])
            .collect();
        let model = bundled(&m).unwrap();
        let held = pairs(include_str!("../../data/translationese-holdout.tsv")).unwrap();
        let mut ranked = 0;
        for &(good, bad) in &held {
            assert!(!train.contains(good) && !train.contains(bad));
            let (g, b) = (
                model.assess(good, &m).unwrap(),
                model.assess(bad, &m).unwrap(),
            );
            assert!(g.score.is_finite() && b.score.is_finite());
            ranked += usize::from(b.score > g.score);
        }
        assert!(ranked * 4 >= held.len() * 3);
    }
}
