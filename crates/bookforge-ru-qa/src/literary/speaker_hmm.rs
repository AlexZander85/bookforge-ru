//! Finite-state speaker model. The observed tags are anchors, not predictions.
use super::speakers::{Attribution, Turn};
use crate::{MorphEngine, check_first_person_gender_slips_with_morph, normalize_gender};

const MAX_SPEAKERS: usize = 8;
const MAX_GAP: usize = 6;
const MIN_POSTERIOR: f64 = 0.86;

#[derive(Debug)]
struct Estimate {
    state: usize,
    probability: f64,
}

fn normalize(row: &mut [f64]) {
    let mass: f64 = row.iter().sum();
    for x in row {
        *x /= mass;
    }
}

fn transition(k: usize, same: f64, from: usize, to: usize) -> f64 {
    if from == to {
        same
    } else {
        (1.0 - same) / (k - 1) as f64
    }
}

// Scale each time step independently so even very long exchanges keep finite posteriors.
fn decode(emissions: &[Vec<f64>], same: f64) -> Vec<Estimate> {
    let Some(first) = emissions.first() else {
        return Vec::new();
    };
    let k = first.len();
    let mut scores = vec![0.0; k];
    let mut previous = vec![1.0 / k as f64; k];
    let mut forward = Vec::with_capacity(emissions.len());
    let mut links = Vec::with_capacity(emissions.len());
    for row in emissions {
        let mut next = vec![0.0; k];
        let mut path = vec![0; k];
        let mut best = vec![f64::NEG_INFINITY; k];
        for j in 0..k {
            let weight = |i| transition(k, same, i, j);
            next[j] = row[j] * (0..k).map(|i| previous[i] * weight(i)).sum::<f64>();
            let (idx, score) = (0..k)
                .map(|i| (i, scores[i] + weight(i).ln()))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            path[j] = idx;
            best[j] = score + row[j].ln();
        }
        normalize(&mut next);
        forward.push(next.clone());
        links.push(path);
        scores = best;
        previous = next;
    }
    let mut state = (0..k)
        .max_by(|a, b| scores[*a].total_cmp(&scores[*b]))
        .unwrap();
    let mut backward = vec![1.0; k];
    let mut estimates = Vec::with_capacity(emissions.len());
    for t in (0..emissions.len()).rev() {
        let mass: f64 = (0..k).map(|i| forward[t][i] * backward[i]).sum();
        estimates.push(Estimate {
            state,
            probability: forward[t][state] * backward[state] / mass,
        });
        state = links[t][state];
        let mut prior: Vec<f64> = (0..k)
            .map(|i| {
                (0..k)
                    .map(|j| transition(k, same, i, j) * emissions[t][j] * backward[j])
                    .sum()
            })
            .collect();
        normalize(&mut prior);
        backward = prior;
    }
    estimates.reverse();
    estimates
}

fn evidence(text: &str, people: &[&str], genders: &[Option<&str>], m: &MorphEngine) -> Vec<f64> {
    let line = text
        .trim_start_matches(|c: char| c.is_whitespace() || "—–«“\"".contains(c))
        .split(" — ")
        .next()
        .unwrap_or_default();
    let address = line
        .split_once(',')
        .map(|(name, _)| name.trim().to_lowercase());
    let disagrees = |g| !check_first_person_gender_slips_with_morph(line, g, m).is_empty();
    let gender = match (disagrees("m"), disagrees("f")) {
        (true, false) => Some("she"),
        (false, true) => Some("he"),
        _ => None,
    };
    people
        .iter()
        .zip(genders)
        .map(|(person, g)| {
            let vocative = if address.as_deref() == Some(person.to_lowercase().as_str()) {
                0.04
            } else {
                1.0
            };
            let agreement = match (gender, *g) {
                (Some(a), Some(b)) if a != b => 0.07,
                (Some(_), None) => 0.5,
                _ => 1.0,
            };
            vocative * agreement
        })
        .collect()
}

fn stable_speaker(a: &Attribution) -> Option<&str> {
    a.speaker.as_deref().filter(|_| !a.inferred)
}

fn roster(run: &[Attribution]) -> Vec<&str> {
    let mut people: Vec<_> = run.iter().filter_map(stable_speaker).collect();
    people.sort_unstable();
    people.dedup();
    people
}

pub(super) fn resolve(
    run: &mut [Attribution],
    turns: &[Turn<'_>],
    characters: &[(String, String)],
    m: &MorphEngine,
) {
    if run.len() < 3 {
        return;
    }
    let people = roster(run);
    if !(2..=MAX_SPEAKERS).contains(&people.len())
        || people.iter().any(|n| matches!(*n, "он" | "она"))
    {
        return;
    }
    let anchors: Vec<_> = run
        .iter()
        .map(|a| stable_speaker(a).and_then(|n| people.iter().position(|p| *p == n)))
        .collect();
    let consecutive = anchors
        .windows(2)
        .filter(|p| p[0].is_some() && p[1].is_some());
    let (mut repeats, mut observed) = (1.0, 10.0);
    for p in consecutive {
        observed += 1.0;
        if p[0] == p[1] {
            repeats += 1.0;
        }
    }
    let genders = people
        .iter()
        .map(|name| {
            let g = if *name == "рассказчик" {
                turns[0].narrator
            } else {
                super::speakers::gender(name, characters)
            };
            g.and_then(normalize_gender)
                .filter(|g| matches!(*g, "he" | "she"))
        })
        .collect::<Vec<_>>();
    let emissions: Vec<_> = turns
        .iter()
        .zip(&anchors)
        .map(|(t, anchor)| match anchor {
            Some(s) => (0..people.len())
                .map(|i| if *s == i { 1.0 } else { 0.0 })
                .collect(),
            None => evidence(t.target, &people, &genders, m),
        })
        .collect();
    let path = decode(&emissions, repeats / observed);
    let names: Vec<_> = people.iter().map(|s| s.to_string()).collect();
    let mut prev = None;
    let mut next = anchors
        .iter()
        .enumerate()
        .filter(|(_, s)| s.is_some())
        .map(|(i, _)| i)
        .peekable();
    for (i, (a, p)) in run.iter_mut().zip(path).enumerate() {
        if anchors[i].is_some() {
            prev = next.next();
            continue;
        }
        let bounded = prev
            .zip(next.peek())
            .is_some_and(|(lo, hi)| hi - lo <= MAX_GAP);
        let candidate = &names[p.state];
        let compatible = a.speaker.as_ref().is_none_or(|old| old == candidate);
        // A strong alternation prior must never override a conflicting gender or vocative.
        a.inferred =
            bounded && compatible && emissions[i][p.state] >= 0.5 && p.probability >= MIN_POSTERIOR;
        a.speaker = a.inferred.then(|| candidate.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_path_and_marginals_match_enumeration() {
        let emissions = vec![vec![1., 0.], vec![0.6, 0.3], vec![0.2, 0.8], vec![0., 1.]];
        let result = decode(&emissions, 0.25);
        let mut total = 0.0;
        let mut masses = [0.0; 4];
        let mut best = (0.0, 0usize);
        for path in 0usize..16 {
            let bit = |t: usize| (path >> t) & 1;
            let mut weight = 0.5;
            for t in 0..4 {
                weight *= emissions[t][bit(t)];
                if t > 0 {
                    weight *= if bit(t) == bit(t - 1) { 0.25 } else { 0.75 };
                }
            }
            total += weight;
            if weight > best.0 {
                best = (weight, path);
            }
            for t in 0..4 {
                if bit(t) == result[t].state {
                    masses[t] += weight;
                }
            }
        }
        for (i, p) in result.iter().enumerate() {
            assert_eq!(p.state, (best.1 >> i) & 1);
            assert!((p.probability - masses[i] / total).abs() < 1e-12);
        }
    }

    #[test]
    fn long_symmetric_run_has_no_preferred_speaker() {
        assert!(decode(&[], 0.1).is_empty());
        let seq = vec![vec![0.01; 3]; 4096];
        assert!(
            decode(&seq, 0.1)
                .iter()
                .all(|p| (p.probability - 1.0 / 3.0).abs() < 1e-10)
        );
    }
}
