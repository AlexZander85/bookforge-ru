//! Conditional style ranges from other passages of this book, never model instructions.
use super::{
    cohesion::Links,
    rhythm,
    speakers::{Attribution, Turn},
};
use crate::{MorphEngine, morph_qa::WORD_TOKEN_RE};
use bookforge_core::marker::strip_marker_tokens;
use serde::Serialize;
use std::collections::BTreeMap;

const MIN_SENTENCES: usize = 8;
const MIN_PEERS: usize = 4;
const MAX_PEERS: usize = 24;

#[derive(Default)]
struct Sample {
    first: usize,
    last: usize,
    blocks: usize,
    en: Vec<usize>,
    ru: Vec<usize>,
    en_links: Links,
    ru_links: Links,
    #[cfg(feature = "syntax")]
    bilingual: super::semantic::bilingual::Pair,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Band {
    pub n: usize,
    pub low: f64,
    pub median: f64,
    pub high: f64,
}

fn band(mut values: Vec<f64>) -> Option<Band> {
    let n = values.len();
    if n < MIN_PEERS {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let at = |q: f64| {
        let rank = q * (n - 1) as f64;
        let i = rank.floor() as usize;
        values[i] + (values[(i + 1).min(n - 1)] - values[i]) * rank.fract()
    };
    Some(Band {
        n,
        low: at(0.15),
        median: at(0.50),
        high: at(0.85),
    })
}

#[derive(Debug, Serialize)]
pub struct Window {
    pub first: usize,
    pub last: usize,
    pub blocks: usize,
    pub scene: usize,
    pub register: &'static str,
    pub speaker: Option<String>,
    pub en_count: usize,
    pub ru_count: usize,
    pub en_mean: f64,
    pub ru_mean: f64,
    pub en_spread: f64,
    pub ru_spread: f64,
    pub distance: f64,
    pub flattening: f64,
    pub en_cohesion: Option<f64>,
    pub ru_cohesion: Option<f64>,
    pub shared_en: usize,
    pub shared_ru: usize,
    pub length_ratio: Option<Band>,
    pub flattening_range: Option<Band>,
    pub cohesion_loss_range: Option<Band>,
    pub transfer: Option<super::transfer::Transfer>,
    #[cfg(feature = "syntax")]
    pub bilingual: super::semantic::bilingual::Comparison,
    pub flags: Vec<&'static str>,
}

fn lengths(sentences: &[String]) -> impl Iterator<Item = usize> + '_ {
    sentences
        .iter()
        .map(|s| WORD_TOKEN_RE.find_iter(s).count())
        .filter(|n| *n > 0)
}

impl Sample {
    fn record(&mut self, idx: usize, source: &str, target: &str, m: &MorphEngine) {
        let en = m.split_sentences_en(source);
        let ru = m.split_sentences_ru(target);
        if en.is_empty() || ru.is_empty() {
            return;
        }
        if self.blocks == 0 {
            self.first = idx;
        }
        self.last = idx;
        self.blocks += 1;
        self.en.extend(lengths(&en));
        self.ru.extend(lengths(&ru));
        self.en_links.add_paragraph(&en, m, true);
        self.ru_links.add_paragraph(&ru, m, false);
        #[cfg(feature = "syntax")]
        self.bilingual.add(&en, &ru, m);
    }

    fn finish(self, scene: usize, speaker: Option<&str>, register: &'static str) -> Option<Window> {
        if self.en.len().min(self.ru.len()) < MIN_SENTENCES || speaker.is_some() && self.blocks < 4
        {
            return None;
        }
        let shape = rhythm::compare(&self.en, &self.ru)?;
        let enough = self.en_links.pairs.min(self.ru_links.pairs) >= 6;
        Some(Window {
            first: self.first,
            last: self.last,
            scene,
            blocks: self.blocks,
            register,
            speaker: speaker.map(str::to_owned),
            en_count: self.en.len(),
            ru_count: self.ru.len(),
            en_mean: shape.source.mean,
            ru_mean: shape.target.mean,
            en_spread: shape.source.spread,
            ru_spread: shape.target.spread,
            distance: shape.distance,
            flattening: shape.flattening(),
            en_cohesion: self.en_links.mean().filter(|_| enough),
            ru_cohesion: self.ru_links.mean().filter(|_| enough),
            shared_en: self.en_links.shared,
            shared_ru: self.ru_links.shared,
            length_ratio: None,
            flattening_range: None,
            cohesion_loss_range: None,
            transfer: None,
            #[cfg(feature = "syntax")]
            bilingual: self.bilingual.compare(),
            flags: Vec::new(),
        })
    }
}

impl Window {
    fn loss(&self) -> Option<f64> {
        Some(self.en_cohesion? - self.ru_cohesion?)
    }

    fn assess(&mut self) {
        if let Some(b) = self.flattening_range
            && self.distance > 0.20
            && self.flattening > 0.18
            && self.flattening > b.high + 0.07
            && self.ru_spread < self.en_spread * 0.60
        {
            self.flags.push("RHYTHM-FLAT");
        }
        if let (Some(b), Some(loss)) = (self.cohesion_loss_range, self.loss())
            && self.shared_en >= 3
            && self.shared_ru * 2 < self.shared_en
            && loss > 0.10
            && loss > b.high + 0.05
        {
            self.flags.push("COHESION-DROP");
        }
        if let Some(b) = self.length_ratio {
            let ratio = self.ru_mean / self.en_mean;
            if ratio < b.low * 0.68 || ratio > b.high * 1.48 {
                self.flags.push(if self.speaker.is_some() {
                    "VOICE-SHIFT"
                } else {
                    "SCENE-SHIFT"
                });
            }
        }
    }

    fn source_distance(&self, other: &Self) -> f64 {
        (self.en_mean / other.en_mean).ln().abs()
            + (self.en_spread - other.en_spread).abs()
            + 0.25 * (self.en_count as f64 / other.en_count as f64).ln().abs()
    }
}

fn calibrate(samples: &mut [Window]) {
    let mut groups = BTreeMap::new();
    for (i, s) in samples.iter().enumerate() {
        groups
            .entry((s.register, s.speaker.clone()))
            .or_insert_with(Vec::new)
            .push(i);
    }
    for group in groups.values() {
        for (position, &idx) in group.iter().enumerate() {
            let s = &samples[idx];
            // Bound neighbor search on long books. Selection never uses the current RU value.
            let neighborhood = &group[position.saturating_sub(96)..group.len().min(position + 97)];
            let mut candidates: Vec<_> = neighborhood
                .iter()
                .copied()
                .filter(|&j| j != idx)
                .map(|j| (s.source_distance(&samples[j]), j))
                .filter(|(d, _)| *d <= 0.85)
                .collect();
            candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let peers: Vec<_> = candidates
                .iter()
                .take(MAX_PEERS)
                .map(|&(_, i)| &samples[i])
                .collect();
            let ratios = band(peers.iter().map(|p| p.ru_mean / p.en_mean).collect());
            let flattening = band(peers.iter().map(|p| p.flattening).collect());
            let cohesion = band(peers.iter().filter_map(|p| p.loss()).collect());
            let current = &mut samples[idx];
            current.length_ratio = ratios;
            current.flattening_range = flattening;
            current.cohesion_loss_range = cohesion;
            current.assess();
        }
    }
}

fn voice<'a>(note: &'a Attribution, dialogue: bool, source: &'a str) -> Option<&'a str> {
    if !dialogue || note.inferred || !note.findings.is_empty() {
        return None;
    }
    note.speaker
        .as_deref()
        .filter(|s| !matches!(*s, "" | "он" | "она" | "они" | "я"))
        .or_else(|| super::speakers::named_voice(source))
}

fn dialogue(source: &str, target: &str) -> bool {
    source.trim_start().starts_with(['“', '‘', '"', '—', '–'])
        || target.trim_start().starts_with(['—', '–'])
}

fn line(text: &str, english: bool) -> &str {
    if english {
        if let Some(quoted) = text.strip_prefix('‘') {
            return quoted
                .split_once("’ ")
                .map_or_else(|| quoted.trim_end_matches('’'), |(body, _)| body);
        }
        return text
            .trim_start_matches(['“', '‘', '"'])
            .split(['”', '"'])
            .next()
            .unwrap_or(text)
            .trim_end_matches('’');
    }
    text.trim_start_matches(['—', '–', '«'])
        .split(" — ")
        .next()
        .unwrap_or(text)
        .trim_end_matches('»')
}

pub fn analyze(
    turns: &[Turn<'_>],
    notes: &[Attribution],
    nonfiction: bool,
    m: &MorphEngine,
) -> Vec<Window> {
    let mut windows = Vec::new();
    if turns.len() != notes.len() {
        return windows;
    }
    let mut pending = BTreeMap::<(&'static str, Option<&str>), Sample>::new();
    let mut scene = 0;
    for (i, (t, note)) in turns.iter().zip(notes).enumerate() {
        let src = strip_marker_tokens(t.source);
        let ru = strip_marker_tokens(t.target);
        let separator = !src.contains(char::is_alphabetic) || !ru.contains(char::is_alphabetic);
        if separator || i > 0 && t.section != turns[i - 1].section {
            for ((register, who), sample) in std::mem::take(&mut pending) {
                windows.extend(sample.finish(scene, who, register));
            }
            scene += 1;
        }
        if separator {
            continue;
        }
        let dialogue = dialogue(&src, &ru);
        let register = if dialogue {
            "dialogue"
        } else if nonfiction {
            "nonfiction"
        } else {
            "prose"
        };
        let who = voice(note, dialogue, t.source);
        let sample = pending.entry((register, who)).or_default();
        let (en, ru) = if dialogue {
            (line(src.trim(), true), line(ru.trim(), false))
        } else {
            (src.trim(), ru.trim())
        };
        sample.record(i, en, ru, m);
        if sample.en.len() >= 12 && (who.is_none() || sample.blocks >= 4) {
            windows.extend(std::mem::take(sample).finish(scene, who, register));
        }
    }
    for ((register, who), sample) in pending {
        windows.extend(sample.finish(scene, who, register));
    }
    windows.sort_by_key(|s| s.first);
    calibrate(&mut windows);
    for w in &mut windows {
        w.transfer = super::transfer::compare(
            w.en_mean,
            w.en_spread,
            w.ru_mean,
            w.ru_spread,
            nonfiction,
            w.en_cohesion,
        );
        if w.flags.is_empty() && w.transfer.as_ref().is_some_and(|t| t.atypical) {
            w.flags.push("STYLE-TRANSFER");
        }
        #[cfg(feature = "syntax")]
        if w.flags.is_empty() && w.bilingual.review.is_some() {
            w.flags.push("SEMANTIC-STYLE");
        }
    }
    windows
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(scene: usize, who: Option<&str>, ru: &[usize]) -> Window {
        Sample {
            first: scene * 10,
            last: scene * 10 + 7,
            blocks: 8,
            en: vec![2, 18, 2, 18, 2, 18, 2, 18],
            ru: ru.to_vec(),
            ..Default::default()
        }
        .finish(scene, who, if who.is_some() { "dialogue" } else { "prose" })
        .unwrap()
    }
    #[test]
    fn explicit_name_only_without_bible() {
        let note = Attribution::default();
        assert_eq!(voice(&note, true, "“Go,” Kyr said."), Some("Kyr"));
        assert_eq!(
            voice(&note, true, "‘Stay,’ said Ste Etienne."),
            Some("Ste Etienne")
        );
        assert_eq!(voice(&note, true, "“No,” he said."), None);
        assert_eq!(voice(&note, true, "“No,” Kyr said. “Go,” Avi said."), None);
    }
    #[test]
    fn a_quoted_ship_name_is_not_a_speaker() {
        assert!(!dialogue(
            "The Garveneer was one of many.",
            "«Гарвенир» был одним из многих."
        ));
        assert!(dialogue("‘Stay,’ she said.", "— Стой, — сказала она."));
    }
    #[test]
    fn speakers_and_scene_boundaries_never_mix() {
        let m = MorphEngine::bundled().unwrap();
        let turn = Turn {
            source: "‘I won’t leave,’ she said.",
            target: "— Не уйду, — сказала Анна.",
            section: "a",
            narrator: None,
        };
        assert_eq!(line(turn.source, true), "I won’t leave,");
        let mut turns = vec![turn; 24];
        let mut notes: Vec<_> = (0..24)
            .map(|i| Attribution {
                speaker: Some(
                    if i % 2 == 0 {
                        "Анна"
                    } else {
                        "Кирилл"
                    }
                    .into(),
                ),
                ..Default::default()
            })
            .collect();
        let full = analyze(&turns, &notes, false, &m);
        assert_eq!(full.len(), 2);
        assert!(full.iter().all(|s| s.blocks == 12 && s.en_mean == 4.0));
        for t in &mut turns[12..] {
            t.section = "b";
        }
        assert!(analyze(&turns, &notes, false, &m).is_empty());
        for n in &mut notes {
            n.inferred = true;
        }
        assert!(
            analyze(&turns, &notes, false, &m)
                .iter()
                .all(|s| s.speaker.is_none())
        );
    }
    #[test]
    fn separate_voices_exclude_self_and_require_context() {
        let mut rows: Vec<_> = (0..4)
            .map(|i| sample(i, Some("Кир"), &[2, 18, 2, 18, 2, 18, 2, 18]))
            .collect();
        rows.push(sample(4, Some("Кир"), &[10; 8]));
        rows.push(sample(5, Some("Ави"), &[10; 8]));
        calibrate(&mut rows);
        assert!(rows[4].flags.contains(&"RHYTHM-FLAT"));
        assert_eq!(rows[4].flattening_range.unwrap().n, 4);
        assert!(rows[5].length_ratio.is_none());
        assert!(rows[5].flags.is_empty());
    }
    #[test]
    fn absolute_smoothing_alone_is_not_an_outlier() {
        let mut rows: Vec<_> = (0..6).map(|i| sample(i, None, &[10; 8])).collect();
        calibrate(&mut rows);
        assert!(rows.iter().all(|w| w.flags.is_empty()));
        for n in 0..=3 {
            assert!(band(vec![1.0; n]).is_none());
        }
    }
    #[test]
    fn lost_nouns_require_supported_local_outlier() {
        let mut rows: Vec<_> = (0..5)
            .map(|i| sample(i, None, &[2, 18, 2, 18, 2, 18, 2, 18]))
            .collect();
        for r in &mut rows {
            r.en_cohesion = Some(0.2);
            r.ru_cohesion = Some(0.2);
            r.shared_en = 4;
            r.shared_ru = 4;
        }
        rows[0].ru_cohesion = Some(0.0);
        rows[0].shared_ru = 0;
        calibrate(&mut rows);
        assert_eq!(rows[0].flags, ["COHESION-DROP"]);
    }
}
