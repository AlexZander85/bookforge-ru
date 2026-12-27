use flate2::read::GzDecoder;
use serde::Serialize;
use std::{collections::HashMap, io::Read, sync::LazyLock};

#[derive(Clone, Copy)]
struct Norm {
    values: [u8; 5],
    axes: [u8; 7],
}

fn inflate(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .expect("validated embedded data");
    out
}

static NORMS: LazyLock<HashMap<String, Norm>> = LazyLock::new(|| {
    let raw = inflate(include_bytes!(
        "../../../data/semantic/psycholinguistic_norms.bin.gz"
    ));
    let axes = inflate(include_bytes!(
        "../../../data/semantic/semantic_registers.bin.gz"
    ));
    assert_eq!(&raw[..4], b"VNR1");
    assert_eq!(&axes[..4], b"VSR2");
    assert_eq!(&raw[4..8], &axes[4..8]);
    let n = u32::from_le_bytes(raw[4..8].try_into().unwrap()) as usize;
    assert_eq!((axes[8], axes.len()), (16, 9 + 8 * n));
    let mut index = HashMap::with_capacity(n);
    let mut pos = 8;
    for block in axes[9..].as_chunks::<8>().0 {
        let len = raw[pos] as usize;
        let word = std::str::from_utf8(&raw[pos + 1..pos + 1 + len]).unwrap();
        pos += 1 + len;
        index.insert(
            word.to_owned(),
            Norm {
                values: raw[pos..pos + 5].try_into().unwrap(),
                axes: block[..7].try_into().unwrap(),
            },
        );
        pos += 7;
    }
    assert_eq!((pos, index.len()), (raw.len(), n));
    index
});

const AXES: [&str; 14] = [
    "sensual",
    "surreal",
    "reverent",
    "pastoral",
    "curatorial",
    "civic",
    "tabloid",
    "moral_mission",
    "buzzword",
    "direct_response",
    "future",
    "hostile",
    "playful_wit",
    "ornate",
];

#[derive(Default, Clone, Copy)]
pub(super) struct Ratings {
    tokens: usize,
    matched: usize,
    sum: [f64; 5],
    count: [usize; 5],
    axes: [f64; 14],
}

#[derive(Debug, Clone, Serialize)]
pub struct Profile {
    pub content: usize,
    pub matched: usize,
    pub valence: Option<f64>,
    pub arousal: Option<f64>,
    pub dominance: Option<f64>,
    pub concreteness: Option<f64>,
    pub imageability: Option<f64>,
    pub support: [usize; 5],
    pub register: std::collections::BTreeMap<&'static str, f64>,
}

impl Ratings {
    pub(super) fn observe(&mut self, lemma: &str, word: &str, negated: bool) {
        self.tokens += 1;
        let Some(norm) = NORMS.get(lemma).or_else(|| NORMS.get(word)) else {
            return;
        };
        self.matched += 1;
        for (i, b) in norm.values.iter().enumerate() {
            if *b == 0 || (negated && i < 3) {
                continue;
            }
            let unit = f64::from(*b - 1) / 254.;
            self.sum[i] += if i == 0 { unit * 2. - 1. } else { unit };
            self.count[i] += 1;
        }
        for (i, v) in self.axes.iter_mut().enumerate() {
            let b = norm.axes[i / 2];
            let n = if i % 2 == 0 { b >> 4 } else { b & 15 };
            if n != 8 {
                *v += f64::from(n) * 6.4 / 15. - 3.2;
            }
        }
    }

    pub(super) fn add(&mut self, other: Self) {
        self.tokens += other.tokens;
        self.matched += other.matched;
        for i in 0..5 {
            self.sum[i] += other.sum[i];
            self.count[i] += other.count[i];
        }
        for (v, b) in self.axes.iter_mut().zip(other.axes) {
            *v += b;
        }
    }

    pub(super) fn mean(&self, i: usize) -> Option<f64> {
        (self.count[i] > 0).then(|| self.sum[i] / self.count[i] as f64)
    }

    pub(super) fn profile(&self) -> Profile {
        let mut register = std::collections::BTreeMap::new();
        if self.matched > 0 {
            for (axis, sum) in AXES.into_iter().zip(self.axes) {
                register.insert(axis, sum / self.matched as f64);
            }
        }
        Profile {
            content: self.tokens,
            matched: self.matched,
            valence: self.mean(0),
            arousal: self.mean(1),
            dominance: self.mean(2),
            concreteness: self.mean(3),
            imageability: self.mean(4),
            support: self.count,
            register,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_is_unknown_and_negation_is_not_inversion() {
        assert_eq!(NORMS.len(), 41346);
        let mut a = Ratings::default();
        a.observe("zzyzxq", "zzyzxq", false);
        assert!(a.profile().register.is_empty() && a.mean(0).is_none());
        a.observe("happy", "happier", true);
        assert!(a.mean(0).is_none());
        a.observe("happy", "happier", false);
        assert!(a.mean(0).unwrap() > 0.);
        assert_eq!(a.profile().register.len(), 14);
        let mut b = Ratings::default();
        b.observe("stone", "stones", false);
        assert!(b.mean(3).unwrap() > a.mean(3).unwrap());
        a.add(b);
        assert_eq!(a.profile().matched, 3);
    }
}
