use super::{Term, order};
use serde::Deserialize;
use std::{collections::HashSet, sync::LazyLock};

#[derive(Deserialize)]
struct Model {
    base_margin: f64,
    learning_rate: f64,
    feature_dim: usize,
    trees: Vec<Tree>,
}
#[derive(Deserialize)]
struct Tree {
    nodes: Vec<Node>,
}
#[derive(Deserialize)]
struct Node {
    is_leaf: bool,
    feature_idx: usize,
    threshold: f64,
    left: usize,
    right: usize,
    leaf_value: f64,
}
static MODEL: LazyLock<Model> = LazyLock::new(|| {
    let model: Model = serde_json::from_reader(flate2::read::GzDecoder::new(
        &include_bytes!("../../../../data/semantic/literary-gbrt.json.gz")[..],
    ))
    .expect("validated yake-next GBRT");
    assert_eq!(model.feature_dim, 18);
    model
});

impl Tree {
    // The <= branch and sigmoid clamp follow yake-next 0.1.2 (src/model.rs).
    fn predict(&self, features: &[f64; 18]) -> f64 {
        let mut i = 0;
        for _ in 0..self.nodes.len() {
            let node = &self.nodes[i];
            if node.is_leaf {
                return node.leaf_value;
            }
            i = if features[node.feature_idx] <= node.threshold {
                node.left
            } else {
                node.right
            };
        }
        unreachable!("cycle in embedded term model")
    }
}

fn predict(features: &[f64; 18]) -> f64 {
    let z = MODEL.trees.iter().fold(MODEL.base_margin, |z, t| {
        z + MODEL.learning_rate * t.predict(features)
    });
    1. / (1. + (-z.clamp(-30., 30.)).exp())
}

pub(super) fn select(terms: &mut [Term]) {
    let Some(peak) = terms.first().map(|t| t.score.max(f64::EPSILON)) else {
        return;
    };
    for t in terms.iter_mut() {
        t.literary_score = predict(&t.features);
        t.relevance = 0.72 * t.literary_score + 0.28 * t.score / peak;
    }
    let mut related = HashSet::new();
    for i in 0..terms.len().min(256) {
        let score = |t: &Term| t.relevance - 0.10 * f64::from(related.contains(&t.text));
        let Some((best, _)) = terms[i..].iter().enumerate().min_by(|(_, a), (_, b)| {
            score(b)
                .total_cmp(&score(a))
                .then_with(|| b.relevance.total_cmp(&a.relevance))
                .then_with(|| b.literary_score.total_cmp(&a.literary_score))
                .then_with(|| order(a, b))
        }) else {
            break;
        };
        terms.swap(i, i + best);
        related.extend(terms[i].related.iter().cloned());
    }
    if let Some(tail) = terms.get_mut(256..) {
        tail.sort_by(|a, b| {
            b.relevance
                .total_cmp(&a.relevance)
                .then_with(|| order(a, b))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tree_threshold_and_nonconstant_model() {
        let leaf = |v| Node {
            is_leaf: true,
            leaf_value: v,
            left: 0,
            right: 0,
            feature_idx: 0,
            threshold: 0.,
        };
        let tree = Tree {
            nodes: vec![
                Node {
                    is_leaf: false,
                    feature_idx: 0,
                    threshold: 0.5,
                    left: 1,
                    right: 2,
                    leaf_value: 0.,
                },
                leaf(-1.),
                leaf(1.),
            ],
        };
        assert_eq!(tree.predict(&[0.5; 18]), -1.);
        assert_eq!(tree.predict(&[0.50001; 18]), 1.);
        assert_eq!(MODEL.trees.len(), 56);
        assert_ne!(predict(&[0.; 18]), predict(&[1.; 18]));
        assert!(predict(&[1.; 18]).is_finite());
    }
}
