//! Local EN→RU draft models. The runtime emits only reviewed guidance.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod context;
mod decisions;
mod preflight;
pub use preflight::AdviceStats;
pub(crate) use preflight::{append_notes, planned, reserve_tokens};
pub use preflight::{context_preview, english_source, prompt_version};

#[derive(Deserialize)]
struct Predictor {
    trigger: String,
    hint: String,
    threshold: f64,
    eligible: bool,
    intercept: f64,
    weights: BTreeMap<String, f64>,
}

#[derive(Deserialize)]
struct Phrase {
    ru: String,
    count: usize,
    total: usize,
    books: usize,
}

#[derive(Deserialize)]
pub struct DraftAdvice {
    version: u32,
    models: BTreeMap<String, Predictor>,
    phrases: BTreeMap<String, Phrase>,
}

#[derive(Debug, Serialize)]
pub struct Preview<'a> {
    pub scores: BTreeMap<&'a str, f64>,
    pub hint: Option<&'a str>,
    pub expression: Option<(&'a str, &'a str)>,
}

impl DraftAdvice {
    pub fn from_json(data: &str) -> Result<Self, String> {
        let model: Self = serde_json::from_str(data).map_err(|e| e.to_string())?;
        if !matches!(model.version, 1 | 2) || model.models.is_empty() {
            return Err("unsupported or empty draft model".into());
        }
        if model.version == 2
            && !["subject", "mixed"].iter().all(|k| {
                model
                    .models
                    .get(*k)
                    .is_some_and(|p| p.eligible && p.trigger == "i he she we they")
            })
        {
            return Err("incomplete v2 subject models".into());
        }
        for (name, p) in model.models.iter().filter(|(_, p)| p.eligible) {
            let supported = matches!(
                name.as_str(),
                "subject" | "possessive" | "it" | "would" | "poss_dep" | "existential"
            ) || (model.version == 2 && name == "mixed");
            if !supported
                || !(0.0..=1.0).contains(&p.threshold)
                || p.weights.is_empty()
                || p.trigger.is_empty()
                || p.hint.trim().is_empty()
            {
                return Err(format!("invalid or unsupported active predictor {name}"));
            }
        }
        Ok(model)
    }

    pub fn preview(&self, source: &str) -> Preview<'_> {
        self.analyze(source, false)
    }

    fn analyze(&self, source: &str, phrase_first: bool) -> Preview<'_> {
        let lower = source.to_ascii_lowercase().replace('’', "'");
        let words: Vec<_> = lower
            .split(|c: char| !c.is_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let mut result = Preview {
            scores: BTreeMap::new(),
            hint: None,
            expression: None,
        };
        if words.len() < 2 {
            return result;
        }
        result.expression = self.expression(&lower);
        if !(4..=250).contains(&words.len()) || (phrase_first && result.expression.is_some()) {
            return result;
        }
        let mut best = 0.0;
        let mut feats = None;
        let mut decisions_ready = false;
        for (name, p) in self.models.iter().filter(|(_, p)| p.eligible) {
            let triggers: Vec<_> = p.trigger.split_whitespace().collect();
            let hits = words
                .iter()
                .filter(|w| triggers.contains(w))
                .take(2)
                .count();
            let subject = matches!(name.as_str(), "subject" | "mixed");
            if hits < if subject { 2 } else { 1 } {
                continue;
            }
            let x = feats.get_or_insert_with(|| features(source, &words));
            if self.version == 2 && subject {
                if !decisions_ready {
                    x.extend(decisions::context(source, &words));
                    decisions_ready = true;
                }
                if !decisions::applicable(name, x, &words) {
                    continue;
                }
            }
            let z = x.iter().fold(p.intercept, |v, (k, n)| {
                v + p.weights.get(k).copied().unwrap_or_default() * n
            });
            let score = 1.0 / (1.0 + (-z).exp());
            result.scores.insert(name.as_str(), score);
            if score >= p.threshold && score > best {
                result.hint = Some(&p.hint);
                best = score;
            }
        }
        result
    }

    fn expression(&self, lower: &str) -> Option<(&str, &str)> {
        let mut found = Vec::new();
        for part in
            lower.split(|c: char| !(c.is_ascii_lowercase() || c == '\'' || c.is_whitespace()))
        {
            let words: Vec<_> = part
                .split_whitespace()
                .map(|w| w.trim_matches('\''))
                .collect();
            for n in 2..=4 {
                for span in words.windows(n) {
                    let lookup = || {
                        let [a, poss, b] = span else { return None };
                        if !matches!(
                            *poss,
                            "my" | "your" | "his" | "her" | "its" | "our" | "their"
                        ) {
                            return None;
                        }
                        self.phrases.get_key_value(&format!("{a} * {b}"))
                    };
                    if let Some((en, v)) =
                        self.phrases.get_key_value(&span.join(" ")).or_else(lookup)
                        && v.books >= 3
                        && v.count >= 6
                        && v.count <= v.total
                    {
                        found.push((n, v.count as f64 / v.total as f64, en, v));
                    }
                }
            }
        }
        found
            .into_iter()
            .max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))
            .map(|(_, _, en, v)| (en.as_str(), v.ru.as_str()))
    }
}

fn features(source: &str, words: &[&str]) -> BTreeMap<String, f64> {
    let mut x = BTreeMap::new();
    for word in words {
        let n = x.entry(format!("w:{word}")).or_insert(0.0_f64);
        *n = (*n + 1.0).min(3.0);
    }
    for k in [6, 12, 20, 30, 45, 65, 90, 130, 180] {
        if words.len() >= k {
            x.insert(format!("n{k}"), 1.0);
        }
    }
    for mark in ",.!?:;—".chars() {
        x.insert(
            format!("p{mark}"),
            source.matches(mark).take(5).count() as f64,
        );
    }
    if source.starts_with(['“', '‘', '"', '\'']) {
        x.insert("quote".into(), 1.0);
    }
    x.insert(format!("first:{}", words[0]), 1.0);
    for pair in words.windows(2) {
        x.insert(format!("b:{} {}", pair[0], pair[1]), 1.0);
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;
    const MODEL: &str = r#"{"version":1,"models":{"subject":{"trigger":"i he she we they","hint":"test","eligible":true,"threshold":0.8,"intercept":-1,"weights":{"w:i":1,"b:i know":1}}},"phrases":{"just in case":{"ru":"на всякий случай","count":9,"total":17,"books":5}}}"#;

    #[test]
    fn advice_has_source_guards_and_known_scores() {
        let m = DraftAdvice::from_json(MODEL).unwrap();
        let p = m.preview("I know what I saw, just in case.");
        assert!((p.scores["subject"] - 0.880797077978).abs() < 1e-10);
        assert_eq!(p.hint, Some("test"));
        assert_eq!(p.expression, Some(("just in case", "на всякий случай")));
        let low = m.preview("I ran and I ran.");
        assert!(low.hint.is_none());
        let negative = m.preview("I know just in cases like this.");
        assert!(negative.scores.is_empty() && negative.expression.is_none());
        assert!(
            m.preview("He found it just. In case of rain.")
                .expression
                .is_none()
        );
        assert!(m.preview("").hint.is_none());
    }

    #[test]
    fn advice_rejects_other_versions_and_unsupported_active_tasks() {
        assert!(DraftAdvice::from_json(&MODEL.replace("version\":1", "version\":2")).is_err());
        assert!(DraftAdvice::from_json(&MODEL.replace("subject", "unknown")).is_err());
    }
}
