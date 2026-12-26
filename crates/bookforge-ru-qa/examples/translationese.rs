use bookforge_ru_qa::MorphEngine;
use bookforge_ru_qa::literary::translationese::{ALERT, Detector, TRAINING, pairs};
use std::collections::HashSet;
use std::io::{self, BufRead};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (train, test) = match args.as_slice() {
        [] => (
            TRAINING.to_string(),
            Some(include_str!("../data/translationese-holdout.tsv").to_string()),
        ),
        [train, eval] if eval == "--score" => (std::fs::read_to_string(train)?, None),
        [train, eval] => (
            std::fs::read_to_string(train)?,
            Some(std::fs::read_to_string(eval)?),
        ),
        _ => {
            return Err("usage: translationese [TRAIN.tsv HOLDOUT.tsv | TRAIN.tsv --score]".into());
        }
    };
    let m = MorphEngine::bundled()?;
    let model = Detector::train(&train, &m)?;
    let Some(test) = test else {
        for (i, line) in io::stdin().lock().lines().enumerate() {
            match model.assess(&line?, &m) {
                Some(r) => println!(
                    "{}\t{:.5}\t{}\t{}",
                    i + 1,
                    r.score,
                    r.flagged(),
                    r.reasons.join(", ")
                ),
                None => println!("{}\tabstain", i + 1),
            }
        }
        return Ok(());
    };
    let seen: HashSet<_> = pairs(&train)?
        .into_iter()
        .flat_map(|(a, b)| [a, b])
        .collect();
    let eval = pairs(&test)?;
    if eval.is_empty() {
        return Err("empty holdout".into());
    }
    let mut ranked = 0;
    let mut flags = [0; 2];
    let mut brier = 0.;
    for (i, &(good, bad)) in eval.iter().enumerate() {
        if seen.contains(good) || seen.contains(bad) {
            return Err(format!("pair {} overlaps training data", i + 1).into());
        }
        let a = model.assess(good, &m).ok_or("ineligible control")?;
        let b = model.assess(bad, &m).ok_or("ineligible contrast")?;
        ranked += usize::from(b.score > a.score);
        flags[0] += usize::from(a.flagged());
        flags[1] += usize::from(b.flagged());
        brier += a.score.powi(2) + (1. - b.score).powi(2);
        println!(
            "{}\t{:.4}\t{:.4}\t{}\t{}",
            i + 1,
            a.score,
            b.score,
            a.flagged(),
            b.flagged()
        );
    }
    println!(
        "pairs={} ranked={ranked} threshold={ALERT} flags_edited={} flags_stilted={} brier={:.4}",
        eval.len(),
        flags[0],
        flags[1],
        brier / (2 * eval.len()) as f64
    );
    Ok(())
}
