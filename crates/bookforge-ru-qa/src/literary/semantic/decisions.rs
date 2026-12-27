use super::{scenes::Passage, terms};
use crate::{MorphEngine, literary::speakers::named_voice};
use serde::Serialize;

#[derive(Default)]
pub struct Context {
    rows: Vec<Row>,
    section: String,
}

struct Row {
    block: usize,
    mode: &'static str,
    boundary: bool,
    speaker: Option<String>,
    features: [f64; LOCAL],
}

const LOCAL: usize = 26;
const NEAR: usize = 12;
const BOOK: usize = 6;
pub const WIDTH: usize = LOCAL + NEAR + BOOK;

#[derive(Serialize)]
pub struct Frame {
    pub block: usize,
    pub mode: &'static str,
    pub local: usize,
    pub x: Vec<f64>,
}

fn flag(value: bool) -> f64 {
    f64::from(u8::from(value))
}

#[derive(serde::Deserialize)]
struct Classifier {
    intercept: f64,
    weights: Vec<f64>,
}

impl Classifier {
    fn score(&self, x: &[f64]) -> f64 {
        let z = self
            .weights
            .iter()
            .zip(x)
            .fold(self.intercept, |sum, (w, f)| sum + w * f);
        1. / (1. + (-z).exp())
    }
}

#[derive(serde::Deserialize)]
struct Model {
    schema: usize,
    threshold: f64,
    book: Classifier,
    scene: Classifier,
}

static MODEL: std::sync::LazyLock<Model> = std::sync::LazyLock::new(|| {
    let model: Model = serde_json::from_str(include_str!("../../../data/scene-v1.json"))
        .expect("validated scene decisions");
    assert_eq!(model.schema, 1);
    assert_eq!(model.book.weights.len(), WIDTH);
    assert_eq!(model.scene.weights.len(), WIDTH);
    assert!((0.5..1.).contains(&model.threshold));
    model
});

#[derive(Debug, Clone, Serialize)]
pub struct Citation {
    pub block: usize,
    pub book_score: f64,
    pub scene_score: f64,
}

impl Frame {
    pub fn citation(&self) -> Option<Citation> {
        if self.x.len() != WIDTH || self.x[2] == 0. || [10, 16, 25].iter().any(|&i| self.x[i] != 0.)
        {
            return None;
        }
        let book_score = MODEL.book.score(&self.x);
        let scene_score = MODEL.scene.score(&self.x);
        (book_score >= MODEL.threshold && scene_score >= MODEL.threshold).then_some(Citation {
            block: self.block,
            book_score,
            scene_score,
        })
    }
}

impl Context {
    pub(super) fn citations(&self) -> Vec<Citation> {
        if self
            .rows
            .iter()
            .filter(|r| r.features[0] > 0.)
            .take(16)
            .count()
            < 16
        {
            return Vec::new();
        }
        self.frames().filter_map(|row| row.citation()).collect()
    }

    pub fn analyze(&mut self, block: usize, section: &str, text: &str, m: &MorphEngine) {
        let mut p = Passage::default();
        let sentences = m.split_sentences_en(text);
        for sentence in &sentences {
            p.add(&terms::tokenize(sentence, m));
        }
        self.push(block, section, text, &p, sentences.len());
    }

    pub(super) fn push(
        &mut self,
        block: usize,
        section: &str,
        text: &str,
        p: &Passage,
        sentences: usize,
    ) {
        let boundary = self.section != section
            || self
                .rows
                .last()
                .is_none_or(|v| v.block.checked_add(1) != Some(block) || v.features[0] == 0.);
        if self.section != section {
            section.clone_into(&mut self.section);
        }
        let s = text.trim();
        let mode = p.classify(s);
        let speaker = if mode == "dialogue" {
            named_voice(s).map(str::to_owned)
        } else {
            None
        };
        let norm = s.to_ascii_lowercase().replace('’', "'");
        let words: Vec<_> = norm
            .split(|c: char| !c.is_ascii_alphabetic() && c != '\'')
            .filter(|w| !w.is_empty())
            .collect();
        let has = |list: &[&str]| flag(words.iter().any(|w| list.contains(w)));
        let first = words.first().copied().unwrap_or("");
        let quote = s.starts_with(['“', '‘', '"']);
        let features = [
            (p.words.min(200) as f64) / 40.,
            (sentences.min(12) as f64) / 4.,
            flag(quote),
            flag(s.ends_with(['”', '’', '"'])),
            flag(s.contains('?')),
            flag(s.contains('!')),
            flag(s.contains([':', ';'])),
            flag(s.contains(['—', '–'])),
            s.matches(',').count().min(6) as f64 / 3.,
            has(&["said", "says"]),
            has(&[
                "asked",
                "replied",
                "called",
                "cried",
                "told",
                "whispered",
                "shouted",
            ]),
            has(&[
                "wrote",
                "writes",
                "read",
                "quoted",
                "according",
                "letter",
                "email",
                "article",
                "titled",
                "called",
                "published",
                "report",
            ]),
            has(&["you", "your", "you're", "you've", "you'll"]),
            has(&["i", "my", "me", "i'm", "i've"]),
            has(&["he", "she", "they", "her", "him"]),
            flag(norm.contains("n't") || norm.contains("'ll") || norm.contains("'re")),
            flag(speaker.is_some()),
            flag(s.chars().any(|c| c.is_ascii_digit())),
            flag(first == "i"),
            flag(matches!(first, "and" | "but" | "so" | "yet")),
            flag(mode == "description"),
            flag(mode == "inner"),
            flag(matches!(mode, "explanation" | "reasoning")),
            p.ratings.mean(3).unwrap_or(0.5),
            p.ratings.mean(1).unwrap_or(0.5),
            flag(words.windows(2).any(|w| {
                matches!(
                    w,
                    ["i" | "he" | "she" | "they", "said" | "asked" | "replied"]
                )
            })),
        ];
        self.rows.push(Row {
            block,
            mode,
            boundary,
            speaker,
            features,
        });
    }

    fn profile(&self) -> [f64; BOOK] {
        let mut sums = [0.; BOOK];
        let mut n = 0.;
        for row in &self.rows {
            let x = &row.features;
            if x[0] == 0. {
                continue;
            }
            n += 1.;
            for (sum, value) in
                sums.iter_mut()
                    .zip([x[2], x[0].min(2.), x[11], x[18], x[17], x[12]])
            {
                *sum += value;
            }
        }
        if n == 0. {
            return sums;
        }
        [
            (4. * sums[0] / n).min(1.),
            sums[1] / n,
            3. * sums[2] / n,
            (3. * sums[3] / n).min(1.),
            (10. * sums[4] / n).min(1.),
            3. * sums[5] / n,
        ]
    }

    pub fn frames(&self) -> impl Iterator<Item = Frame> + '_ {
        let profile = self.profile();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.features[0] > 0.)
            .map(move |(i, row)| {
                let mut x = row.features.to_vec();
                let prev = self.rows[..i].last().filter(|_| !row.boundary);
                let next = self
                    .rows
                    .get(i + 1)
                    .filter(|n| !n.boundary && n.features[0] > 0.);
                for side in [prev, next] {
                    let f = side.map_or([0.; LOCAL], |r| r.features);
                    x.extend([flag(side.is_some()), f[2], f[4], f[11], f[0]]);
                }
                let mut nearby = 0.;
                let mut same = 0.;
                for j in i.saturating_sub(2)..=(i + 2).min(self.rows.len() - 1) {
                    if i == j
                        || self.rows[i.min(j) + 1..=i.max(j)]
                            .iter()
                            .any(|v| v.boundary)
                    {
                        continue;
                    }
                    let n = &self.rows[j];
                    nearby += n.features[2];
                    same += flag(row.speaker.is_some() && row.speaker == n.speaker);
                }
                x.extend([nearby / 4., same / 2.]);
                x.extend(profile);
                Frame {
                    block: row.block,
                    mode: row.mode,
                    local: LOCAL,
                    x,
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dialogue_tags_block_the_advice_and_small_samples_abstain() {
        let mut x = vec![0.; WIDTH];
        x[2] = 1.;
        x[0] = 2.;
        x[11] = 1.;
        x[WIDTH - 5] = 1.6;
        x[WIDTH - 2] = 1.;
        let mut frame = Frame {
            block: 1,
            mode: "dialogue",
            local: LOCAL,
            x,
        };
        assert!(frame.citation().is_some());
        frame.x[16] = 1.;
        assert!(frame.citation().is_none());
        assert!(Context::default().citations().is_empty());
    }

    #[test]
    fn context_never_crosses_chapters_gaps_or_breaks() {
        let m = MorphEngine::bundled().unwrap();
        let mut c = Context::default();
        for (i, k, s) in [
            (0, "a", "“Stay.”"),
            (1, "a", "“What?”"),
            (2, "b", "“Wait.”"),
            (3, "b", "***"),
            (4, "b", "“Here.”"),
            (7, "b", "“Now.”"),
        ] {
            c.analyze(i, k, s, &m);
        }
        let a: Vec<_> = c.frames().collect();
        assert_eq!(a.len(), 5);
        assert_eq!(a[0].x[LOCAL + 7], 1.);
        assert_eq!(a[1].x[LOCAL + 1], 1.);
        assert_eq!(a[1].x[LOCAL + 5], 0.);
        for row in &a[2..] {
            assert_eq!(row.x.len(), WIDTH);
            assert_eq!(&row.x[LOCAL..LOCAL + NEAR], &[0.; NEAR]);
            assert_eq!(row.x[LOCAL + NEAR], 1.);
        }
    }
}
