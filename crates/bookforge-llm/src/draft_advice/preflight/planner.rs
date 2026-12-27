use super::{
    V2_BATCH, V2_LITE_BATCH, V2_LITE_SEGMENT, V2_SEGMENT, conflicts_with_refrain, propose,
};
use crate::TranslationRunConfig;
use bookforge_core::{
    marker::strip_marker_tokens, segment::estimate_tokens, style::WordplayAllusion,
};
use std::collections::BTreeMap;

pub(super) const BATCH: &str = "batch_v5_enru_3a3d92db_n8ef57352_lit1_ctx1_sense2_plan2";
pub(super) const SEGMENT: &str = "v3_enru_3a3d92db_n8ef57352_lit1_ctx1_sense2_plan2";
pub(super) const LITE_BATCH: &str = "batch_v5_enru_3a3d92db_n8ef57352_lit1_ctx1_sense2lite_plan2";
pub(super) const LITE_SEGMENT: &str = "v3_enru_3a3d92db_n8ef57352_lit1_ctx1_sense2lite_plan2";

pub(super) fn base(version: &str) -> Option<&'static str> {
    match version
        .strip_suffix("_plan1")
        .or_else(|| version.strip_suffix("_plan2"))?
    {
        V2_BATCH => Some(V2_BATCH),
        V2_SEGMENT => Some(V2_SEGMENT),
        V2_LITE_BATCH => Some(V2_LITE_BATCH),
        V2_LITE_SEGMENT => Some(V2_LITE_SEGMENT),
        _ => None,
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct AdviceStats {
    pub candidates: usize,
    pub delivered: usize,
    pub lines: usize,
    pub tokens: usize,
    pub duplicates: usize,
    pub tree_seen: usize,
    pub tree_eligible: usize,
    pub implicit: usize,
    pub distinct: usize,
    pub citations: usize,
    pub modal: usize,
    pub idioms: usize,
}

impl AdviceStats {
    pub(crate) fn add(&mut self, other: Self) {
        self.candidates += other.candidates;
        self.delivered += other.delivered;
        self.lines += other.lines;
        self.tokens += other.tokens;
        self.duplicates += other.duplicates;
        self.tree_seen += other.tree_seen;
        self.tree_eligible += other.tree_eligible;
        self.implicit += other.implicit;
        self.distinct += other.distinct;
        self.citations += other.citations;
        self.modal += other.modal;
        self.idioms += other.idioms;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Modal,
    Play,
    Idiom,
    Distinct,
    Phrase,
    Citation,
    Implicit,
    Parallel,
    Focus,
    #[default]
    Style,
}

#[derive(Default)]
pub(super) struct Signal {
    pub kind: Kind,
    pub confidence: u16,
}

impl Signal {
    pub(super) fn set(&mut self, kind: Kind, confidence: f64) {
        self.kind = kind;
        self.confidence = (confidence.clamp(0., 1.) * 100.).round() as u16;
    }

    fn value(&self) -> i32 {
        // Relative error risk and editorial impact. These are policy weights, not calibrated odds.
        let (risk, impact) = match self.kind {
            Kind::Modal => (10, 10),
            Kind::Play => (9, 10),
            Kind::Distinct => (9, 9),
            Kind::Idiom => (8, 9),
            Kind::Phrase => (6, 7),
            Kind::Citation => (6, 6),
            Kind::Implicit => (6, 6),
            Kind::Parallel => (6, 7),
            Kind::Focus => (5, 6),
            Kind::Style => (3, 5),
        };
        risk * impact * i32::from(self.confidence) / 10
    }
}

const HEADER: &str = "По блокам, если уместно:";
const IMPLICIT: &str = "В жесте можно обойтись без «свой».";
const DISTINCT: &str = "Сохрани, чья это часть тела.";
const CITATION: &str = "Если это цитата, ставь «…» без тире.";

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Value {
    modal: usize,
    play: usize,
    benefit: i32,
}

#[derive(Clone, Copy, Default)]
struct Choice {
    value: Value,
    picks: [usize; 3],
}

struct Line {
    kind: Kind,
    text: String,
    count: usize,
    gain: i32,
}

type Groups = BTreeMap<(Kind, String), Vec<(usize, i32)>>;

fn alternatives(kind: Kind, hint: &str, mut hits: Vec<(usize, i32)>) -> Vec<Line> {
    hits.sort_by_key(|&(pos, value)| (std::cmp::Reverse(value), pos));
    hits.truncate(6);
    let mut result = Vec::new();
    let mut benefit = 0;
    for (i, &(_, value)) in hits.iter().enumerate() {
        // Diminishing returns prevent the same generic hint from monopolizing a batch.
        benefit += value / [1, 2, 3, 4, 5, 6][i];
        let mut ids: Vec<_> = hits[..=i].iter().map(|h| h.0).collect();
        ids.sort_unstable();
        let positions = ids
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let text = format!("\n{positions}. {hint}");
        let gain = benefit - estimate_tokens(&text) as i32;
        result.push(Line {
            kind,
            text,
            count: i + 1,
            gain,
        });
    }
    result
}

fn extend(dp: &mut [Vec<Option<Choice>>], lines: &[Line], start: usize) {
    // Visiting rows backwards allows only one variant of a group.
    for depth in (1..=3).rev() {
        let (prev, next) = dp.split_at_mut(depth);
        for (bytes, state) in prev[depth - 1].iter().enumerate() {
            if let Some(c) = state {
                update(&mut next[0], *c, bytes, depth, lines, start);
            }
        }
    }
}

fn update(
    row: &mut [Option<Choice>],
    old: Choice,
    bytes: usize,
    depth: usize,
    lines: &[Line],
    start: usize,
) {
    for (i, line) in lines.iter().enumerate() {
        let Some(slot) = row.get_mut(bytes + line.text.len()) else {
            continue;
        };
        let mut c = old;
        c.value.modal += usize::from(line.kind == Kind::Modal) * line.count;
        c.value.play += usize::from(line.kind == Kind::Play) * line.count;
        c.value.benefit += line.gain;
        c.picks[depth - 1] = start + i;
        if slot.is_none_or(|prior| c.value > prior.value) {
            *slot = Some(c);
        }
    }
}

fn pack(groups: Groups, cap: usize, extra: &mut String, stats: &mut AdviceStats) {
    let Some(room) = cap.checked_sub(HEADER.len() + 2) else {
        return;
    };
    if groups.is_empty() {
        return;
    }
    let mut dp = vec![vec![None; room + 1]; 4];
    dp[0][0] = Some(Choice::default());
    let mut lines = Vec::new();
    for ((kind, hint), hits) in groups {
        let variants = alternatives(kind, &hint, hits);
        extend(&mut dp, &variants, lines.len());
        lines.extend(variants);
    }
    let best = dp
        .iter()
        .enumerate()
        .flat_map(|(depth, row)| {
            row.iter()
                .enumerate()
                .filter_map(move |(size, c)| Some((depth, size, c.as_ref()?)))
        })
        .max_by_key(|(_, size, c)| (c.value, std::cmp::Reverse(*size)));
    let Some((depth, _, chosen)) = best.filter(|(depth, _, _)| *depth > 0) else {
        return;
    };
    let prefix = extra.len();
    if !extra.is_empty() {
        extra.push_str("\n\n");
    }
    extra.push_str(HEADER);
    for &id in &chosen.picks[..depth] {
        let line = &lines[id];
        extra.push_str(&line.text);
        stats.delivered += line.count;
        stats.lines += 1;
        match line.kind {
            Kind::Distinct => stats.distinct += line.count,
            Kind::Implicit => stats.implicit += line.count,
            Kind::Citation => stats.citations += line.count,
            Kind::Modal => stats.modal += line.count,
            Kind::Play | Kind::Idiom => stats.idioms += line.count,
            _ => {}
        }
    }
    stats.tokens = estimate_tokens(&extra[prefix..]);
    debug_assert!(extra.len() - prefix <= cap && stats.tokens <= cap.div_ceil(4));
}
struct Scope<'a> {
    config: &'a TranslationRunConfig,
    version: &'static str,
    cards: &'a [WordplayAllusion],
    allowed: &'a [String],
}

impl Scope<'_> {
    fn duplicate(&self, hint: &str) -> bool {
        self.config
            .style
            .as_ref()
            .is_some_and(|s| s.rendered_block.contains(hint))
            || self
                .config
                .glossary
                .prompt_extra
                .as_ref()
                .is_some_and(|s| s.contains(hint))
    }

    fn candidate(
        &self,
        kind: &str,
        source: &str,
        id: &str,
        block: &str,
        stats: &mut AdviceStats,
    ) -> Option<(Signal, String)> {
        use bookforge_core::style::PossessorAdvice::{Distinct, Implicit};
        if !matches!(kind, "paragraph" | "quote") {
            return None;
        }
        let voice = self
            .config
            .style
            .as_ref()
            .and_then(|s| s.sheet.as_ref())
            .map(|s| &s.voice);
        let tree = voice.and_then(|v| v.possessor_blocks.get(block));
        stats.tree_seen += usize::from(tree.is_some());
        let g = &self.config.glossary;
        if g.guidance_by_segment.contains_key(id) || g.radar_hints_by_segment.contains_key(id) {
            return None;
        }
        let glossary = g
            .entries_by_segment
            .get(id)
            .is_some_and(|items| !items.is_empty());
        let clean = strip_marker_tokens(source);
        let text = clean.trim();
        let mut signal = Signal::default();
        let version = if glossary {
            super::LITERARY_BATCH
        } else {
            self.version
        };
        let prior = (kind == "paragraph")
            .then(|| {
                if self.config.prompt_version.ends_with("_plan2") {
                    super::propose_current(text, version, &mut signal)
                } else {
                    propose(text, version, &mut signal)
                }
            })
            .flatten();
        if let Some((rank, hint)) = &prior {
            if *rank == 3
                && self
                    .cards
                    .iter()
                    .any(|c| hint.starts_with(&format!("«{}».", c.source)))
                || self.duplicate(hint)
            {
                stats.duplicates += 1;
                return None;
            }
            if *rank == 1 && conflicts_with_refrain(text, hint, self.allowed) {
                return None;
            }
        }
        let eligible = (tree.is_some() || voice.is_some_and(|v| v.citation_blocks.contains(block)))
            && !glossary
            && text.len() <= 4096
            && prior.as_ref().is_none_or(|(rank, _)| *rank < 2)
            && !matches!(signal.kind, Kind::Parallel)
            && !prior.as_ref().is_some_and(|(_, h)| {
                super::DECISIONS
                    .models
                    .get("would")
                    .is_some_and(|p| p.hint == *h)
            })
            && !self
                .cards
                .iter()
                .any(|c| text.to_lowercase().contains(&c.source.to_lowercase()))
            && (self.allowed.is_empty()
                || !bookforge_ru_qa::literary::motifs::protected_opening(text, self.allowed));
        if eligible && let Some(cue) = tree {
            let (tag, hint, confidence) = match cue {
                Distinct => (Kind::Distinct, DISTINCT, 0.95),
                Implicit => (Kind::Implicit, IMPLICIT, 0.90),
            };
            if !self.duplicate(hint) && !self.duplicate(cue.hint()) {
                stats.tree_eligible += 1;
                signal.set(tag, confidence);
                return Some((signal, hint.into()));
            }
            stats.duplicates += 1;
            return None;
        }
        if eligible
            && voice.is_some_and(|v| v.citation_blocks.contains(block))
            && text.starts_with(['“', '‘', '"'])
            && !self.duplicate(CITATION)
        {
            signal.set(Kind::Citation, 0.80);
            return Some((signal, CITATION.into()));
        }
        let (_, hint) = prior?;
        Some((signal, hint))
    }
}

pub(super) fn append<'a>(
    extra: &mut String,
    config: &TranslationRunConfig,
    section: &str,
    version: &'static str,
    blocks: impl Iterator<Item = (&'a str, &'a str, &'a str, &'a str)>,
    cap: usize,
) -> AdviceStats {
    let sheet = config.style.as_ref().and_then(|s| s.sheet.as_ref());
    let scope = Scope {
        config,
        version,
        cards: sheet
            .map(|s| bookforge_core::style::effective_wordplay_and_allusions(s, section))
            .unwrap_or_default(),
        allowed: sheet
            .map(|s| bookforge_core::style::effective_echo_exceptions(s, section))
            .unwrap_or_default(),
    };
    let mut stats = AdviceStats::default();
    let mut groups = Groups::new();
    for (i, (kind, text, id, block)) in blocks.enumerate() {
        if let Some((signal, hint)) = scope.candidate(kind, text, id, block, &mut stats) {
            stats.candidates += 1;
            groups
                .entry((signal.kind, hint))
                .or_default()
                .push((i + 1, signal.value()));
        }
    }
    pack(groups, cap, extra, &mut stats);
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    fn selected(groups: Groups, cap: usize) -> (String, AdviceStats) {
        let mut s = String::from("prefix");
        let mut report = AdviceStats::default();
        pack(groups, cap, &mut s, &mut report);
        assert!(s.len() - 6 <= cap);
        (s, report)
    }
    #[test]
    fn chooses_two_complementary_lines_over_one_expensive_line() {
        let groups = Groups::from([
            ((Kind::Phrase, "x".repeat(80)), vec![(1, 300)]),
            ((Kind::Style, "a".repeat(30)), vec![(2, 210)]),
            ((Kind::Focus, "b".repeat(30)), vec![(3, 210)]),
        ]);
        let (s, r) = selected(groups, HEADER.len() + 90);
        assert_eq!((r.lines, r.delivered), (2, 2));
        assert!(s.contains("2. aa") && s.contains("3. bb"));
    }
    #[test]
    fn protects_meaning_and_counts_utf8_and_visible_positions() {
        let groups = Groups::from([
            ((Kind::Modal, "Смысл".into()), vec![(3, 100)]),
            (
                (Kind::Style, "Частый совет".into()),
                (4..14).map(|i| (i, 999)).collect(),
            ),
        ]);
        let (s, r) = selected(groups.clone(), HEADER.len() + 2 + "\n3. Смысл".len());
        assert_eq!(r.modal, 1);
        assert!(s.ends_with("3. Смысл"));
        let (s, r) = selected(groups.clone(), 480);
        assert!(s.contains("4,5,6,7,8,9. "));
        assert_eq!(r.delivered, 7);
        for cap in [0, 1, 2, 116, 160, 200, 480] {
            let (s, r) = selected(groups.clone(), cap);
            assert!(r.tokens <= cap.div_ceil(4));
            assert_eq!(s, selected(groups.clone(), cap).0);
        }
    }
    #[test]
    fn fourth_line_is_not_allowed_and_scores_are_monotone() {
        let mut a = Signal::default();
        a.set(Kind::Style, 0.6);
        let low = a.value();
        a.set(Kind::Style, 0.9);
        assert!(a.value() > low);
        let g = (1..=5)
            .map(|i| {
                (
                    (Kind::Style, format!("hint {i}")),
                    vec![(i, 100 * i as i32)],
                )
            })
            .collect();
        let (s, r) = selected(g, 480);
        assert_eq!(r.lines, 3);
        assert!(s.contains("hint 5") && !s.contains("hint 2"));
    }
}
