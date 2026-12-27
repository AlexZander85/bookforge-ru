use super::{lexicon::Ratings, terms::Token};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Passage {
    pub ratings: Ratings,
    pub words: usize,
    adjectives: usize,
    verbs: usize,
    sensory: usize,
}

impl Passage {
    pub fn add(&mut self, words: &[Token<'_>]) {
        let mut scope = 0_i32;
        for (i, t) in words.iter().enumerate() {
            self.words += 1;
            let word = t.lower.as_str();
            if matches!(word, "but" | "yet" | "however" | "although") {
                scope = 0;
            }
            if matches!(word, "no" | "never" | "not" | "without" | "neither" | "nor")
                || word.ends_with("n't")
            {
                scope = 3;
                continue;
            }
            self.adjectives += usize::from(t.pos == "ADJ");
            self.verbs += usize::from(t.pos == "VERB");
            self.sensory += usize::from(matches!(
                word,
                "smell"
                    | "smelled"
                    | "scent"
                    | "sound"
                    | "taste"
                    | "glow"
                    | "dark"
                    | "bright"
                    | "red"
                    | "blue"
                    | "pale"
                    | "green"
                    | "cold"
                    | "warm"
                    | "silent"
                    | "soft"
                    | "rough"
                    | "white"
                    | "black"
                    | "loud"
            ));
            if matches!(t.pos, "ADJ" | "NOUN" | "VERB" | "ADV")
                && word.len() >= 3
                && (i == 0 || !t.raw.starts_with(char::is_uppercase))
            {
                self.ratings.observe(&t.lemma, word, scope > 0);
            }
            scope = (scope - 1).max(0);
        }
    }

    pub fn classify(&self, s: &str) -> &'static str {
        if self.words == 0 {
            return "unknown";
        }
        let lower = format!(" {} ", s.trim().to_ascii_lowercase());
        let has = |list: &[&str]| list.iter().any(|p| lower.contains(p));
        if s.trim_start().starts_with(['“', '‘', '"', '—', '–']) {
            return "dialogue";
        }
        if has(&[
            " i thought to myself",
            " i wondered",
            " i asked myself",
            " i told myself",
            " i kept thinking",
            " he thought to himself",
            " she thought to herself",
            " i couldn't help thinking",
            " i couldn’t help thinking",
        ]) || (s.contains('?')
            && has(&[" how could i ", " what if i ", " why had i ", " why did i "]))
        {
            return "inner";
        }
        if has(&[
            " for example",
            " for instance",
            " in other words",
            " put simply",
            " this means ",
            " is defined as ",
            " to illustrate",
            " that is to say",
            " refers to ",
        ]) {
            return "explanation";
        }
        if has(&[
            " therefore",
            " it follows that",
            " we can conclude",
            " in contrast",
            " consequently",
            " on the other hand",
            " this suggests",
            " thus,",
            " this implies",
        ]) || (has(&[" if "]) && has(&[", then "]))
        {
            return "reasoning";
        }
        if self.words >= 6
            && (self.sensory >= 2
                || (self.adjectives >= 3
                    && self.adjectives >= self.verbs
                    && self.ratings.mean(3).is_some_and(|c| c > 0.55)))
        {
            return "description";
        }
        if self.verbs > 0
            || has(&[
                " then ",
                " suddenly ",
                " later ",
                " went ",
                " came ",
                " walked ",
                " ran ",
            ])
        {
            return "narration";
        }
        "unknown"
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Section {
    pub href: String,
    pub words: usize,
    pub modes: BTreeMap<&'static str, usize>,
    pub profile: super::Profile,
    pub predicted_ru: super::bilingual::Forecast,
    pub bilingual_shift: Option<super::bilingual::Shift>,
    pub cue: Option<&'static str>,
}
#[derive(Default)]
pub(super) struct Chapter {
    pub ratings: Ratings,
    pub words: usize,
    pub modes: BTreeMap<&'static str, usize>,
}
impl Chapter {
    pub fn add(&mut self, kind: &'static str, p: &Passage) {
        *self.modes.entry(kind).or_default() += p.words;
        self.words += p.words;
        self.ratings.add(p.ratings);
    }

    pub fn finish(self, href: String, all: &Self) -> Section {
        let profile = self.ratings.profile();
        let cue = if self.words >= 400 && all.words >= self.words + 400 {
            self.shift(all, &profile)
        } else {
            None
        };
        Section {
            href,
            words: self.words,
            modes: self.modes,
            predicted_ru: super::bilingual::Forecast::from_source(&profile),
            bilingual_shift: if self.words >= 600 && all.words >= self.words + 900 {
                super::bilingual::shift(&profile, &all.ratings.profile())
            } else {
                None
            },
            profile,
            cue,
        }
    }

    fn shift(&self, all: &Self, p: &super::Profile) -> Option<&'static str> {
        let prominent = |kind: &str| {
            let rate =
                |c: &Self| c.modes.get(kind).copied().unwrap_or(0) as f64 / c.words.max(1) as f64;
            rate(self) >= 0.25 && rate(self) > rate(all) + 0.18
        };
        if prominent("inner") {
            Some("Сохрани ход внутренней речи и самоперебивы")
        } else if prominent("explanation") {
            Some("Отделяй пояснения от примеров")
        } else if prominent("reasoning") {
            Some("Различай допущение и вывод")
        } else if prominent("description") && p.support[4] >= 40 {
            Some("Сохрани чувственные подробности описания")
        } else if prominent("dialogue") {
            Some("Удерживай различия голосов в диалоге")
        } else if p.support[1] >= 100 && p.arousal? > all.ratings.mean(1)? + 0.05 {
            Some("Сохрани нарастание напряжения без усилительных добавок")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguish_functions() {
        let m = crate::MorphEngine::bundled().unwrap();
        for (s, kind) in [
            ("“For example,” she said.", "dialogue"),
            ("I wondered how I could ever return.", "inner"),
            ("For example, iron is a metal.", "explanation"),
            ("It follows that we were wrong.", "reasoning"),
            ("A pale blue sky, cold and silent.", "description"),
            ("He ran home and then went to bed.", "narration"),
            ("...", "unknown"),
        ] {
            let mut p = Passage::default();
            p.add(&super::super::terms::tokenize(s, &m));
            assert_eq!(p.classify(s), kind);
        }
    }
}
