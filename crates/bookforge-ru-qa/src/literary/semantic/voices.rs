use super::super::speakers::named_voice;
use regex::Regex;
use serde::Serialize;
use std::{collections::BTreeMap, sync::LazyLock};

static SPEECH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^(?:“([^“”]+)”|"([^"]+)"|‘(.+?)’)(?:\s|$)"#).unwrap());
static DIALECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:ain't|y'all|gonna|gotta|wanna|reckon|kinda|sorta|dunno|lemme|gimme)\b|\b\w{3,}in'(?:\s|$|[,!.?])").unwrap()
});
static CONTRACTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b\w+'(?:s|t|d|ll|ve|re|m)\b").unwrap());

static EXTRA_TAG: LazyLock<Regex> = LazyLock::new(|| {
    let verb = r"(?:says|asks|replies|answers|whispers|muttered|murmured|yelled|added|adds|cried|snapped|called|continued)";
    let name = r"(\p{Lu}[\p{L}'’-]{1,23}(?:\s+\p{Lu}[\p{L}'’-]{1,23})?)";
    Regex::new(&format!(r"^(?:{verb}\s+{name}\b|{name}\s+{verb}\b)")).unwrap()
});

fn extra_name(suffix: &str) -> Option<&str> {
    let tag = EXTRA_TAG.captures(suffix.trim_start())?;
    let name = tag.get(1).or_else(|| tag.get(2))?.as_str();
    let first = name.split_whitespace().next()?;
    (!matches!(
        first,
        "The"
            | "You"
            | "He"
            | "She"
            | "It"
            | "We"
            | "They"
            | "Someone"
            | "His"
            | "Her"
            | "My"
            | "One"
            | "Nobody"
            | "That"
            | "Then"
            | "Everyone"
            | "Somebody"
    ) && !first.chars().all(char::is_uppercase))
    .then_some(name)
}

#[derive(Debug, Default, Serialize, Clone)]
pub struct Voice {
    pub name: String,
    pub turns: usize,
    pub words: usize,
    pub questions: usize,
    pub exclamations: usize,
    pub contractions: usize,
    pub dialect_markers: usize,
    pub possible_irony: usize,
    pub openings: BTreeMap<String, usize>,
    pub cue: Option<&'static str>,
}

#[derive(Default)]
pub(super) struct Voices(BTreeMap<String, Voice>);

impl Voices {
    pub(super) fn add(&mut self, text: &str) {
        let text = text.trim();
        let Some(quote) = SPEECH.captures(text) else {
            return;
        };
        let suffix = &text[quote.get(0).unwrap().end()..];
        let Some(name) = named_voice(text).or_else(|| extra_name(suffix)) else {
            return;
        };
        let Some(body) = quote.iter().skip(1).flatten().next().map(|m| m.as_str()) else {
            return;
        };
        if suffix.contains(['“', '"', '‘']) || name.len() > 48 {
            return;
        }
        let line = body.to_lowercase().replace('’', "'");
        let v = self.0.entry(name.to_owned()).or_insert_with(|| Voice {
            name: name.to_owned(),
            ..Default::default()
        });
        v.turns += 1;
        v.words += line.split_whitespace().count();
        v.exclamations += usize::from(line.contains('!'));
        v.questions += usize::from(line.contains('?'));
        v.dialect_markers += usize::from(DIALECT.is_match(&line));
        v.contractions += usize::from(CONTRACTION.is_match(&line));
        v.possible_irony += usize::from(
            [
                "yeah, right",
                "oh, great",
                "oh, brilliant",
                "as if!",
                "what a surprise",
                "thanks a lot",
            ]
            .iter()
            .any(|phrase| line.contains(phrase)),
        );
        if let Some(start) = line
            .split_whitespace()
            .next()
            .map(|s| s.trim_matches(|c: char| !c.is_alphabetic()))
            && matches!(
                start,
                "well"
                    | "oh"
                    | "hey"
                    | "look"
                    | "listen"
                    | "ah"
                    | "hmm"
                    | "so"
                    | "right"
                    | "okay"
                    | "why"
                    | "now"
                    | "sure"
                    | "yeah"
                    | "no"
                    | "yes"
            )
        {
            *v.openings.entry(start.into()).or_default() += 1;
        }
    }

    pub(super) fn finish(self) -> Vec<Voice> {
        let mut out: Vec<_> = self.0.into_values().filter(|v| v.turns >= 4).collect();
        let other = |f: fn(&Voice) -> usize| out.iter().map(f).sum::<usize>();
        let (n, exc, qs, words) = (
            other(|v| v.turns),
            other(|v| v.exclamations),
            other(|v| v.questions),
            other(|v| v.words),
        );
        for v in &mut out {
            v.openings.retain(|_, c| *c >= 3);
            if v.turns < 8 {
                continue;
            }
            let more = |total: usize, k: usize| {
                n - v.turns >= 8
                    && k >= 4
                    && (k as f64 / (v.turns + 4) as f64)
                        > (total - k) as f64 / (n - v.turns) as f64 + 0.16
            };
            v.cue = if v.dialect_markers >= 3 && v.dialect_markers * 5 >= v.turns {
                Some("сохрани разговорные стяжения без привязки к русскому региону")
            } else if v.possible_irony >= 3 {
                Some("проверь иронию по контексту, не поясняй её")
            } else if v.openings.values().any(|k| *k >= 4 && k * 5 >= v.turns) {
                Some("сохрани привычный зачин реплик")
            } else if more(exc, v.exclamations) {
                Some("сохрани восклицательную интонацию")
            } else if more(qs, v.questions) {
                Some("сохрани вопросительную интонацию")
            } else if n - v.turns >= 8
                && v.words as f64 / (v.turns as f64)
                    < 0.55 * (words - v.words) as f64 / (n - v.turns) as f64
            {
                Some("сохрани лаконичность реплик")
            } else {
                None
            };
        }
        out.sort_by_key(|v| std::cmp::Reverse(v.turns));
        out.truncate(64);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_speakers_and_only_their_words() {
        assert_eq!(extra_name("Ste Etienne says."), Some("Ste Etienne"));
        assert_eq!(extra_name("asks Jane."), Some("Jane"));
        assert_eq!(extra_name("He says."), None);
        let mut vs = Voices::default();
        for _ in 0..8 {
            vs.add("“Well, y’all comin’?” Alice asked.");
            vs.add("“Oh, great!” said Bob.");
            vs.add("“No,” she said.");
            vs.add("“Yes,” Tom said. “No,” Alice said.");
        }
        let v = vs.finish();
        assert_eq!(v.len(), 2);
        assert_eq!(
            (
                v[0].name.as_str(),
                v[0].words,
                v[0].questions,
                v[0].dialect_markers
            ),
            ("Alice", 24, 8, 8)
        );
        assert_eq!((v[1].possible_irony, v[1].exclamations), (8, 8));
        assert!(v.iter().all(|x| x.cue.is_some()));
    }
}
