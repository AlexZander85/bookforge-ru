use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Deserialize)]
struct Model {
    beta: [[f64; 2]; 4],
    limits: [f64; 2],
    cohesion: [f64; 4],
}

static MODEL: LazyLock<Model> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../data/semantic/style-transfer.json"))
        .expect("validated style transfer weights")
});

#[derive(Debug, Serialize)]
pub struct Transfer {
    pub expected_mean: f64,
    pub expected_spread: f64,
    pub expected_cohesion: Option<f64>,
    pub log_length_error: f64,
    pub spread_error: f64,
    pub atypical: bool,
}

pub(super) fn compare(
    en: f64,
    spread: f64,
    ru: f64,
    ru_spread: f64,
    nonfiction: bool,
    en_cohesion: Option<f64>,
) -> Option<Transfer> {
    if en <= 0. || ru <= 0. || ![en, spread, ru, ru_spread].iter().all(|v| v.is_finite()) {
        return None;
    }
    let x = [1., (en / 12.).ln(), spread - 0.4, f64::from(nonfiction)];
    let predict = |j: usize| x.iter().zip(MODEL.beta).map(|(a, b)| a * b[j]).sum::<f64>();
    let expected_mean = predict(0).exp();
    let expected_spread = predict(1).clamp(0., 2.);
    let [bias, links, length, genre] = MODEL.cohesion;
    let expected_cohesion =
        en_cohesion.map(|v| (bias + links * v + length * x[1] + genre * x[3]).clamp(0., 1.));
    let log_length_error = (ru / expected_mean).ln();
    let spread_error = ru_spread - expected_spread;
    Some(Transfer {
        expected_mean,
        expected_spread,
        expected_cohesion,
        log_length_error,
        spread_error,
        atypical: log_length_error.abs() > MODEL.limits[0] || spread_error.abs() > MODEL.limits[1],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn centered_predictors_and_direction() {
        assert!(compare(0., 0., 1., 0., false, None).is_none());
        let a = compare(12., 0.4, 10., 0.4, false, None).unwrap();
        assert!(a.expected_cohesion.is_none());
        assert!((a.expected_mean - 2.293308763892939_f64.exp()).abs() < 1e-8);
        assert!(!a.atypical);
        let b = compare(12., 0.4, 1., 0., true, Some(0.)).unwrap();
        assert!(b.expected_mean > a.expected_mean && b.atypical && b.log_length_error < 0.);
        let c = compare(12., 0.4, 30., 0.9, false, Some(0.2)).unwrap();
        assert!(c.expected_cohesion.unwrap() > b.expected_cohesion.unwrap());
        assert!(c.atypical && c.spread_error > 0. && c.log_length_error > 0.);
    }
}
