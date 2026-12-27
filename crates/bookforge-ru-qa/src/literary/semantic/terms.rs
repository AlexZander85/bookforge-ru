use crate::{
    MorphEngine, idiom_allusion_radar::has_ascii_word_neologism, syntax_parity::nominal_span,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};
mod concepts;
mod ranker;
pub use concepts::Variant;

#[derive(Deserialize)]
struct Background {
    n: usize,
    df: HashMap<String, usize>,
}
static BG: LazyLock<Background> = LazyLock::new(|| {
    serde_json::from_reader(flate2::read::GzDecoder::new(
        &include_bytes!("../../../data/semantic/en-df.json.gz")[..],
    ))
    .expect("validated corpus frequencies")
});
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9]+(?:[-/’'][A-Za-z0-9]+)*(?:\+\+|#)?").unwrap());

pub(super) struct Token<'a> {
    pub raw: &'a str,
    pub lower: String,
    pub lemma: String,
    pub pos: &'a str,
    pub(super) start: usize,
    end: usize,
}
pub(super) fn tokenize<'a>(s: &'a str, m: &'a MorphEngine) -> Vec<Token<'a>> {
    let d = m.en_dict();
    WORD.find_iter(s)
        .map(|a| {
            let raw = a.as_str();
            let lower = raw.to_ascii_lowercase().replace('’', "'");
            let (lemma, pos) = d
                .analyze(&lower)
                .into_iter()
                .next()
                .and_then(|v| Some((v.lemma, d.ud_tag(v.ud)?.pos())))
                .unwrap_or_else(|| (lower.clone(), "X"));
            Token {
                raw,
                lower,
                lemma,
                pos,
                start: a.start(),
                end: a.end(),
            }
        })
        .collect()
}

impl Token<'_> {
    pub(super) fn adjacent(&self, sentence: &str, next: &Self) -> bool {
        sentence[self.end..next.start]
            .chars()
            .all(char::is_whitespace)
    }

    fn upper(&self) -> bool {
        self.raw.starts_with(|c: char| c.is_ascii_uppercase())
    }
    fn tech(&self) -> bool {
        self.raw.contains(|c: char| c.is_ascii_alphabetic())
            && (self.raw.contains(['+', '#', '/'])
                || self.raw.contains(|c: char| c.is_ascii_digit())
                || (self.raw.len() >= 2 && self.raw.bytes().all(|b| b.is_ascii_uppercase())))
    }
    fn head(&self) -> bool {
        matches!(self.pos, "NOUN" | "PROPN" | "X") || self.tech()
    }
    fn modifier(&self) -> bool {
        self.head()
            || self.pos == "ADJ"
            || self.raw.bytes().all(|c| c.is_ascii_digit())
            || matches!(
                self.lower.as_str(),
                "read" | "write" | "type" | "input" | "output"
            )
            || self.lower.ends_with("ing")
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Term {
    pub text: String,
    pub kind: &'static str,
    pub first_block: usize,
    pub count: usize,
    pub sentences: usize,
    pub main_sentences: usize,
    pub idf: f64,
    pub score: f64,
    pub literary_score: f64,
    pub relevance: f64,
    pub syntax: Option<bool>,
    pub variants: Vec<Variant>,
    pub related: Vec<String>,
    pub blocks: usize,
    #[serde(skip)]
    pub features: [f64; 18],
    #[serde(skip)]
    occurrences: Vec<usize>,
}
struct Entry {
    term: Term,
    last: usize,
    neighbors: HashSet<(bool, String)>,
    sample: String,
    span: std::ops::Range<usize>,
}
#[derive(Default)]
pub(super) struct Index {
    entries: HashMap<String, Entry>,
    sentences: usize,
    context: Vec<Vec<String>>,
    blocks: Vec<usize>,
    definitions: HashMap<String, HashSet<String>>,
}

fn idf(word: &str) -> f64 {
    let df = BG.df.get(word).copied().unwrap_or(0);
    1. + ((BG.n + 1) as f64 / (df + 1) as f64).ln()
}

fn single(t: &Token<'_>, at: usize) -> Option<&'static str> {
    if t.lower.contains('\'') {
        return None;
    }
    if t.tech() || concepts::plural_acronym(t.raw).is_some() {
        return Some("technical");
    }
    if t.raw.len() >= 6
        && t.raw.contains('-')
        && t.raw
            .split('-')
            .all(|w| w.len() >= 2 && w.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return Some("hyphenated");
    }
    if t.upper() && at > 0 && t.raw.len() >= 3 && t.head() {
        return Some("name");
    }
    if !t.upper()
        && t.raw.len() >= 6
        && !BG.df.contains_key(&t.lower)
        && t.raw.bytes().all(|c| c.is_ascii_alphabetic() || c == b'-')
    {
        return Some("possible_coinage");
    }
    None
}

impl Index {
    pub(super) fn add(&mut self, block: usize, s: &str, ts: &[Token<'_>]) {
        if s.contains('(') {
            concepts::definitions(s, ts, &mut self.definitions);
        }
        self.context.push(
            ts.iter()
                .filter(|t| {
                    matches!(t.pos, "NOUN" | "PROPN" | "VERB" | "ADJ" | "X") && t.lower.len() >= 3
                })
                .map(|t| t.lemma.to_ascii_lowercase())
                .collect(),
        );
        self.blocks.push(block);
        self.sentences += 1;
        for (i, t) in ts.iter().enumerate() {
            if let Some(kind) = single(t, i) {
                self.record(block, s, ts, i..=i, kind);
            }
            if !t.head() || t.raw.len() < 2 {
                continue;
            }
            for j in (i.saturating_sub(3)..i).rev() {
                let first = &ts[j];
                if !first.modifier()
                    || !s[first.end..ts[j + 1].start]
                        .chars()
                        .all(char::is_whitespace)
                {
                    break;
                }
                if first.raw.len() < 2 || first.raw.bytes().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                let part = &ts[j..=i];
                if part
                    .iter()
                    .any(|w| w.lower.contains('\'') || w.raw.len() > 40)
                {
                    break;
                }
                let kind = if part
                    .iter()
                    .any(|w| w.tech() || w.raw.bytes().all(|c| c.is_ascii_digit()))
                {
                    "technical"
                } else if part.iter().all(Token::upper) {
                    "entity"
                } else {
                    "compound"
                };
                self.record(block, s, ts, j..=i, kind);
            }
        }
    }

    fn record(
        &mut self,
        block: usize,
        s: &str,
        ts: &[Token<'_>],
        span: std::ops::RangeInclusive<usize>,
        kind: &'static str,
    ) {
        let (i, j) = (*span.start(), *span.end());
        let range = ts[i].start..ts[j].end;
        if range.len() > 96 {
            return;
        }
        let text = s[range.clone()]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let key = if kind == "technical" {
            text.clone()
        } else {
            text.to_ascii_lowercase()
        };
        let e = self.entries.entry(key).or_insert_with(|| Entry {
            term: Term {
                text,
                kind,
                first_block: block,
                count: 0,
                sentences: 0,
                main_sentences: 0,
                score: 0.,
                literary_score: 0.,
                relevance: 0.,
                syntax: None,
                idf: ts[span].iter().map(|t| idf(&t.lower)).sum::<f64>() / (j - i + 1) as f64,
                variants: Vec::new(),
                related: Vec::new(),
                blocks: 0,
                features: [0.; 18],
                occurrences: Vec::new(),
            },
            last: 0,
            neighbors: HashSet::new(),
            sample: if i != j && s.len() <= 520 {
                s.to_owned()
            } else {
                String::new()
            },
            span: range,
        });
        e.term.count += 1;
        if e.last != self.sentences {
            e.term.sentences += 1;
            e.term.occurrences.push(self.sentences - 1);
        }
        e.last = self.sentences;
        if let Some(t) = i.checked_sub(1).and_then(|k| ts.get(k)) {
            e.neighbors.insert((false, t.lower.clone()));
        }
        if let Some(t) = ts.get(j + 1) {
            e.neighbors.insert((true, t.lower.clone()));
        }
    }

    pub(super) fn finish(
        self,
        m: &MorphEngine,
        parser: Option<&ensyntax::Parser>,
        min: usize,
        max: usize,
    ) -> Vec<Term> {
        let n = self.entries.len().max(1) as f64;
        let tf = |e: &Entry| e.term.count as f64;
        let mean = self.entries.values().map(tf).sum::<f64>() / n;
        let second = self.entries.values().map(|e| tf(e).powi(2)).sum::<f64>() / n;
        let sd = (second - mean.powi(2)).max(1.).sqrt();
        let mut ranked = Vec::new();
        if max == 0 {
            return Vec::new();
        }
        for mut e in concepts::pool(self.entries, self.definitions, m) {
            let t = &mut e.term;
            if t.count < min.max(2) || t.sentences < 2 {
                continue;
            }
            if t.kind == "possible_coinage"
                && !t.text.contains('-')
                && !has_ascii_word_neologism(m, &t.text)
            {
                continue;
            }
            let freq = t.count as f64;
            let focus = 1. / (1. + 0.5 * e.neighbors.len() as f64 / freq);
            let spread = t.sentences as f64 / self.sentences as f64;
            let z = ((freq - mean) / sd).clamp(-3., 5.);
            t.score = t.idf * (freq.ln_1p() + 0.3 * z + 1.1 * spread + 0.45 * focus);
            t.blocks = t
                .occurrences
                .iter()
                .map(|&i| self.blocks[i])
                .collect::<HashSet<_>>()
                .len();
            t.features = concepts::features(t, focus, spread, z, self.sentences);
            ranked.push(e);
        }
        ranked.sort_by(|a, b| order(&a.term, &b.term));
        let mut result = Vec::new();
        let pool_size = max.max(120);
        for e in ranked.into_iter().take(pool_size.saturating_mul(4)) {
            let mut t = e.term;
            if !e.sample.is_empty() && t.kind == "compound" {
                t.syntax = parser.map(|p| nominal_span(&e.sample, e.span, p, m));
                if t.syntax == Some(true) {
                    t.score *= 1.4;
                }
            }
            t.features[15] = f64::from(t.syntax == Some(true));
            result.push(t);
        }
        result.sort_by(order);
        result.truncate(pool_size);
        concepts::cluster(&mut result, &self.context);
        ranker::select(&mut result);
        result.truncate(max);
        result
    }
}

pub(super) fn has_contrast(terms: &[Term]) -> bool {
    let mut pairs = HashMap::new();
    for t in terms {
        let lower = t.text.to_ascii_lowercase();
        let (family, side, head) = match lower.split_whitespace().collect::<Vec<_>>().as_slice() {
            [op @ ("read" | "write"), head] => ("io", *op, *head),
            [op @ ("input" | "output"), head] => ("direction", *op, *head),
            ["type", n, head] if n.bytes().all(|b| b.is_ascii_digit()) => ("type", *n, *head),
            _ => continue,
        };
        if pairs
            .insert((family, head.to_owned()), side.to_owned())
            .is_some_and(|v| v != side)
        {
            return true;
        }
    }
    false
}

fn order(a: &Term, b: &Term) -> std::cmp::Ordering {
    b.score
        .total_cmp(&a.score)
        .then_with(|| a.text.cmp(&b.text))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merges_supported_variants_and_deduplicates_sentences() {
        let m = MorphEngine::bundled().unwrap();
        let mut index = Index::default();
        for (i, s) in [
            "An artificial intelligence (AI) system uses a neural network.",
            "The AI studied neural networks.",
            "We study artificial intelligence and neural-network methods.",
        ]
        .iter()
        .enumerate()
        {
            index.add(i, s, &tokenize(s, &m));
        }
        let list = index.finish(&m, None, 3, 120);
        let ai = list
            .iter()
            .find(|t| t.text == "artificial intelligence")
            .expect("expanded AI");
        assert_eq!((ai.count, ai.sentences, ai.blocks), (4, 3, 3));
        assert_eq!(ai.main_sentences, 2);
        assert_eq!(ai.variants[0].text, "AI");
        let network = list
            .iter()
            .find(|t| t.text == "neural network")
            .expect("neural network");
        assert_eq!(network.count, 3);
        assert_eq!(network.variants.len(), 2);
    }

    #[test]
    fn acronyms_have_case_sensitive_plural_variants() {
        let m = MorphEngine::bundled().unwrap();
        let mut index = Index::default();
        for (i, s) in [
            "Two GPUs and one GPU.",
            "These GPUs are ready.",
            "GPU memory.",
            "The GPT-3 and GPT-4 models.",
            "Both GPT-3 and GPT-4.",
        ]
        .iter()
        .enumerate()
        {
            index.add(i, s, &tokenize(s, &m));
        }
        let list = index.finish(&m, None, 2, 120);
        let gpu = list.iter().find(|t| t.text == "GPU").unwrap();
        assert_eq!(gpu.count, 4);
        assert_eq!(gpu.variants[0].text, "GPUs");
        assert_eq!(gpu.sentences, 3);
        assert!(
            list.iter()
                .any(|t| t.text == "GPT-3" && t.variants.is_empty())
        );
        assert!(
            list.iter()
                .any(|t| t.text == "GPT-4" && t.variants.is_empty())
        );
    }

    #[test]
    fn distinct_expansions_keep_acronym_separate() {
        let m = MorphEngine::bundled().unwrap();
        let mut index = Index::default();
        for (i, s) in [
            "Artificial intelligence (AI)",
            "An alien invasion (AI)",
            "The AI is ready.",
        ]
        .iter()
        .enumerate()
        {
            index.add(i, s, &tokenize(s, &m));
        }
        let list = index.finish(&m, None, 2, 120);
        assert!(
            list.iter()
                .any(|t| t.text == "AI" && t.count == 3 && t.variants.is_empty())
        );
    }

    #[test]
    fn groups_shared_context_without_losing_contrasts() {
        let m = MorphEngine::bundled().unwrap();
        let mut index = Index::default();
        for (i, text) in [
            "neural network",
            "learning machine",
            "read latency",
            "write latency",
        ]
        .iter()
        .enumerate()
        {
            for j in 0..4 {
                index.add(i * 4 + j, text, &tokenize(text, &m));
            }
        }
        let mut list = index.finish(&m, None, 3, 120);
        assert_eq!(list.len(), 4);
        let mut context = vec![
            vec![
                "training".to_owned(),
                "prediction".to_owned(),
                "pattern".to_owned(),
                "signal".to_owned()
            ];
            16
        ];
        context.extend(vec![vec!["unrelated".to_owned()]; 8]);
        concepts::cluster(&mut list, &context);
        let read = list.iter().find(|t| t.text == "read latency").unwrap();
        assert!(!read.related.iter().any(|w| w == "write latency"));
        assert!(list.iter().any(
            |t| t.text == "neural network" && t.related.iter().any(|w| w == "learning machine")
        ));
        assert!(list.iter().all(|t| t.variants.is_empty() && t.count == 4));
    }

    #[test]
    fn keep_siblings_digits_and_boundaries() {
        let m = MorphEngine::bundled().unwrap();
        let mut idx = Index::default();
        let s = "Type 1 diabetes and Type 2 diabetes. Compare read latency, write latency, C++ and HTTP/3.";
        for i in 0..3 {
            idx.add(i, s, &tokenize(s, &m));
        }
        let list = idx.finish(&m, None, 2, 120);
        assert!(has_contrast(&list));
        assert!(!has_contrast(&list[..1]));
        for expected in [
            "Type 1 diabetes",
            "Type 2 diabetes",
            "read latency",
            "write latency",
            "C++",
            "HTTP/3",
        ] {
            assert!(
                list.iter().any(|t| t.text == expected && t.count == 3),
                "{expected} {list:?}"
            );
        }
        assert!(!list.iter().any(|t| t.text.contains("latency write")));
        assert_eq!(BG.n, 15);
        assert!(idf("the") < idf("zzyzxq"));
    }
}
