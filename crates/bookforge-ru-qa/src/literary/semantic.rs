pub mod bilingual;
pub mod decisions;
mod lexicon;
mod memory;
pub use memory::Thread;
mod terms;
pub use terms::Term;
mod voices;
pub use lexicon::Profile;
pub use voices::Voice;

mod scenes;
use crate::MorphEngine;
pub use scenes::Section;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize)]
pub struct Scene {
    pub first: usize,
    pub last: usize,
    pub mode: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct Plan {
    pub tree_decisions: Vec<crate::syntax_parity::transfer::Decision>,
    pub citations: Vec<decisions::Citation>,
    pub memory: Vec<Thread>,
    pub callbacks: Vec<bookforge_core::style::WordplayAllusion>,
    pub words: usize,
    pub modes: BTreeMap<&'static str, usize>,
    pub profile: Profile,
    pub predicted_ru: bilingual::Forecast,
    pub sections: Vec<Section>,
    pub scenes: Vec<Scene>,
    pub by_mode: BTreeMap<&'static str, Profile>,
    pub voices: Vec<Voice>,
    pub candidates: Vec<Term>,
}

#[derive(Default)]
pub struct Planner {
    transfer: crate::syntax_parity::transfer::Pending,
    context: decisions::Context,
    memory: memory::Index,
    previous: Option<(usize, String)>,
    callbacks: Vec<bookforge_core::style::WordplayAllusion>,
    all: scenes::Chapter,
    chapters: BTreeMap<String, scenes::Chapter>,
    scenes: Vec<Scene>,
    modes: BTreeMap<&'static str, lexicon::Ratings>,
    last: String,
    voices: voices::Voices,
    terms: terms::Index,
}

impl Planner {
    pub fn push(&mut self, block: usize, section: &str, text: &str, m: &MorphEngine) {
        let clean = bookforge_core::marker::strip_marker_tokens(text);
        let text = clean.as_str();
        let remember = self.memory.start(block, section, text);
        if text.len() <= 1024
            && self.callbacks.len() < 3
            && self.last == section
            && let Some((i, previous)) = &self.previous
            && i.checked_add(1) == Some(block)
            && let Some(card) = crate::idiom_sense::spectrum::callback(previous, text)
            && !self.callbacks.iter().any(|v| v.source == card.source)
        {
            self.callbacks.push(card);
        }
        self.previous = (!text.is_empty() && text.len() <= 1024).then(|| (block, text.to_owned()));
        let mut p = scenes::Passage::default();
        let sentences = m.split_sentences_en(text);
        let count = sentences.len();
        for s in sentences {
            let ts = terms::tokenize(&s, m);
            if (4..=24).contains(&ts.len())
                && ts.windows(2).any(|w| {
                    crate::syntax_parity::transfer::Pending::candidate(&w[0].lower, &w[1].lemma)
                })
            {
                self.transfer.queue(block, text, &s);
            }
            if remember {
                self.memory.sentence(block, &s, &ts);
            }
            p.add(&ts);
            self.terms.add(block, &s, &ts);
        }
        self.context.push(block, section, text, &p, count);
        if p.words == 0 {
            return;
        }
        let kind = p.classify(text);
        self.all.add(kind, &p);
        self.modes.entry(kind).or_default().add(p.ratings);
        self.chapters
            .entry(section.to_owned())
            .or_default()
            .add(kind, &p);
        if kind == "dialogue" {
            self.voices.add(text);
        }
        if let Some(prev) = self.scenes.last_mut()
            && prev.last + 1 == block
            && prev.mode == kind
            && self.last == section
        {
            prev.last = block;
        } else {
            self.scenes.push(Scene {
                first: block,
                last: block,
                mode: kind,
            });
        }
        if self.last != section {
            section.clone_into(&mut self.last);
        }
    }

    pub fn finish(
        self,
        m: &MorphEngine,
        parser: Option<&ensyntax::Parser>,
        min: usize,
        max: usize,
    ) -> Plan {
        let sections = self
            .chapters
            .into_iter()
            .map(|(k, v)| v.finish(k, &self.all))
            .collect();
        let profile = self.all.ratings.profile();
        Plan {
            tree_decisions: self.transfer.finish(m, parser),
            citations: self.context.citations(),
            memory: self.memory.finish(&self.callbacks),
            callbacks: self.callbacks,
            words: self.all.words,
            modes: self.all.modes,
            predicted_ru: bilingual::Forecast::from_source(&profile),
            profile,
            sections,
            scenes: self.scenes,
            by_mode: self
                .modes
                .into_iter()
                .map(|(k, v)| (k, v.profile()))
                .collect(),
            voices: self.voices.finish(),
            candidates: self.terms.finish(m, parser, min, max),
        }
    }
}

impl Plan {
    pub fn guidance(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.words < 400 {
            return out;
        }
        let p = &self.profile;
        if p.support[4] >= 100
            && p.concreteness.is_some_and(|x| x >= 0.55)
            && p.imageability.is_some_and(|x| x >= 0.62)
        {
            out.push("Сохрани предметные детали и зримые образы.".into());
        } else if let (Some(lines), Some(narration)) =
            (self.by_mode.get("dialogue"), self.by_mode.get("narration"))
            && lines.support[1].min(narration.support[1]) >= 200
            && lines
                .arousal
                .zip(narration.arousal)
                .is_some_and(|(x, y)| (x - y).abs() > 0.015)
            && (lines.register["hostile"] - narration.register["hostile"]).abs() > 0.08
        {
            out.push("Сохрани разницу в эмоциональном тоне реплик и повествования.".into());
        }
        if let Some((name, cue)) = self.voices.iter().find_map(|v| {
            let name = &v.name;
            (name.len() <= 24 && name.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-'))
                .then_some((name, v.cue?))
        }) {
            out.push(format!("«{name}» — {cue}."));
        }
        if terms::has_contrast(&self.candidates) {
            out.push("Сохрани различающие части парных терминов.".into());
        } else if let Some(t) = self
            .candidates
            .iter()
            .filter(|t| {
                t.syntax == Some(true)
                    && t.main_sentences >= 8
                    && t.idf > 2.35
                    && t.text.split_whitespace().all(|w| w.len() >= 3)
                    && t.text.split_whitespace().count() == 2
                    && t.text.len() <= 36
                    && t.text
                        .bytes()
                        .all(|b| b.is_ascii_alphabetic() || b == b'-' || b == b' ')
            })
            .max_by(|a, b| {
                let priority = |t: &Term| t.score * (0.8 + 0.2 * t.literary_score);
                priority(a).total_cmp(&priority(b))
            })
        {
            out.push(format!(
                "При том же смысле единообразно передавай «{}».",
                t.text
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wordplay_replies_require_adjacency_and_same_section() {
        let m = MorphEngine::bundled().unwrap();
        for (i, section, expected) in [(1, "a", 1), (2, "a", 0), (1, "b", 0)] {
            let mut p = Planner::default();
            p.push(0, "a", "“Break a leg, guys!” she called.", &m);
            p.push(
                i,
                section,
                "“She wants us to break a leg?” he asked, confused.",
                &m,
            );
            let plan = p.finish(&m, None, 2, 12);
            assert_eq!(plan.callbacks.len(), expected);
        }
    }
    #[test]
    fn alias_counts_do_not_override_an_established_draft_term() {
        let m = MorphEngine::bundled().unwrap();
        let mut p = Planner::default();
        for i in 0..12 {
            p.push(i, "chapter", "The neural network was ready.", &m);
        }
        let mut plan = p.finish(&m, None, 2, 120);
        plan.words = 1000;
        let mut alias = plan
            .candidates
            .iter()
            .find(|t| t.text == "neural network")
            .unwrap()
            .clone();
        alias.syntax = Some(true);
        alias.text = "DeepMind cofounders".into();
        alias.main_sentences = 6;
        alias.idf = 2.7;
        alias.score = 11.;
        alias.literary_score = 0.9;
        let mut term = alias.clone();
        term.text = "human moiety".into();
        term.score = 17.;
        term.literary_score = 0.2;
        term.main_sentences = 10;
        plan.candidates = vec![alias];
        assert!(!plan.guidance().iter().any(|s| s.contains("cofounders")));
        plan.candidates.push(term);
        assert!(plan.guidance().iter().any(|s| s.contains("human moiety")));
    }

    #[test]
    fn inline_tags_are_not_technical_terms() {
        let m = MorphEngine::bundled().unwrap();
        let mut p = Planner::default();
        for i in 0..3 {
            p.push(i, "part", "See <m1>HTTP/3</m1> <r1/> now.", &m);
        }
        let plan = p.finish(&m, None, 2, 20);
        assert_eq!(plan.words, 9);
        assert!(plan.candidates.iter().any(|t| t.text == "HTTP/3"));
        assert!(
            !plan
                .candidates
                .iter()
                .any(|t| t.text.contains("m1") || t.text.contains("r1"))
        );
    }

    #[test]
    fn abstains_on_short_inputs_and_respects_boundaries() {
        let m = MorphEngine::bundled().unwrap();
        let mut p = Planner::default();
        for (i, section) in [(0, "a"), (1, "a"), (2, "b"), (4, "b")] {
            p.push(i, section, "I wondered if I could do it.", &m);
        }
        let plan = p.finish(&m, None, 2, 10);
        assert_eq!(plan.scenes.len(), 3);
        assert!(plan.guidance().is_empty());
        assert_eq!(plan.by_mode["inner"].matched, plan.profile.matched);
        assert!(plan.sections.iter().all(|s| s.cue.is_none()));
    }
}
