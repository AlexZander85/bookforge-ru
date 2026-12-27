//! Scale-free sentence length distribution and loss of rhythmic contrast.
#[derive(Clone, Copy, Debug, Default)]
pub struct Distribution {
    pub mean: f64,
    pub spread: f64,
}

fn normalized(lengths: &[usize]) -> Option<(Distribution, Vec<f64>)> {
    if lengths.len() < 2 || lengths.contains(&0) {
        return None;
    }
    let n = lengths.len() as f64;
    let mean = lengths.iter().map(|&v| v as f64).sum::<f64>() / n;
    let mut values: Vec<_> = lengths.iter().map(|&x| x as f64 / mean).collect();
    values.sort_by(f64::total_cmp);
    let spread = values.iter().map(|x| (x - 1.0).abs()).sum::<f64>() / n;
    Some((Distribution { mean, spread }, values))
}

#[derive(Clone, Copy, Debug)]
pub struct Comparison {
    pub source: Distribution,
    pub target: Distribution,
    pub distance: f64,
}

impl Comparison {
    pub fn flattening(self) -> f64 {
        self.source.spread - self.target.spread
    }
}

pub fn compare(source: &[usize], target: &[usize]) -> Option<Comparison> {
    let (source, a) = normalized(source)?;
    let (target, b) = normalized(target)?;
    let (mut i, mut j, mut distance, mut last) = (0, 0, 0.0, 0.0);
    // Integrate |F⁻¹(t)-G⁻¹(t)| over the combined quantile boundaries.
    while i < a.len() && j < b.len() {
        let x = (i + 1) as f64 / a.len() as f64;
        let y = (j + 1) as f64 / b.len() as f64;
        let next = x.min(y);
        distance += (a[i] - b[j]).abs() * (next - last);
        last = next;
        i += usize::from(x <= y);
        j += usize::from(y <= x);
    }
    Some(Comparison {
        source,
        target,
        distance,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn equal_means_can_hide_flattening() {
        let c = compare(&[2, 18], &[10, 10]).unwrap();
        assert_eq!(c.source.mean, c.target.mean);
        assert!((c.distance - 0.8).abs() < 1e-10);
        assert!((c.flattening() - 0.8).abs() < 1e-10);
        assert!(compare(&[10, 10], &[2, 18]).unwrap().flattening() < 0.0);
        assert!(compare(&[50, 100], &[75, 75]).unwrap().distance > 0.3);
    }
    #[test]
    fn scale_order_and_fractional_mass() {
        for n in [vec![], vec![3], vec![0, 3]] {
            assert!(compare(&n, &[3, 5]).is_none());
        }
        assert_eq!(compare(&[3, 1], &[2, 6, 6, 2]).unwrap().distance, 0.0);
        let x = compare(&[1, 3], &[1, 2, 3]).unwrap();
        assert!((x.distance - 1.0 / 6.0).abs() < 1e-10);
    }
}
