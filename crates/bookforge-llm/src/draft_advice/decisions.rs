use std::collections::BTreeMap;

const PERSON: [&str; 5] = ["i", "he", "she", "we", "they"];
const REPORT: [&str; 5] = ["said", "asked", "answered", "replied", "whispered"];

fn emphasis(parts: &[Vec<&str>]) -> bool {
    parts
        .windows(2)
        .any(|p| PERSON.contains(&p[1][0]) && p[0].iter().take(2).eq(p[1].iter().take(2)))
        || parts
            .windows(3)
            .any(|p| PERSON.contains(&p[0][0]) && p.iter().all(|s| s[0] == p[0][0] && s.len() <= 6))
}

pub(super) fn context(source: &str, words: &[&str]) -> BTreeMap<String, f64> {
    let lower = source.to_ascii_lowercase();
    let parts: Vec<Vec<_>> = lower
        .split(['.', '!', '?', '…'])
        .map(|s| {
            s.split(|c: char| !c.is_ascii_lowercase())
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|s| !s.is_empty())
        .collect();
    let counts = PERSON.map(|p| words.iter().filter(|w| **w == p).count());
    let peak = counts.iter().copied().max().unwrap_or_default();
    let persons = counts.iter().filter(|n| **n > 0).count();
    let starts = PERSON.map(|p| parts.iter().filter(|s| s[0] == p).count());
    let direct = words
        .windows(2)
        .any(|w| PERSON.contains(&w[0]) && REPORT.contains(&w[1]));
    let close = lower
        .split_whitespace()
        .collect::<Vec<_>>()
        .windows(3)
        .any(|w| {
            w[0].ends_with(['”', '’', '"', '\''])
                && PERSON.contains(&w[1])
                && REPORT.contains(&w[2].trim_end_matches([',', '.', '!', '?', ';', ':', '…']))
        });
    let joined = words
        .windows(2)
        .filter(|w| matches!(w[0], "and" | "but") && PERSON.contains(&w[1]))
        .count();
    let perceive = words
        .windows(2)
        .any(|w| matches!(w, ["can" | "could", "see" | "hear" | "feel"]));
    [
        ("repeat", peak.min(6)),
        ("persons", persons),
        ("mixed", usize::from(persons > 1)),
        ("chain", usize::from(peak >= 3)),
        ("same_start", starts.into_iter().max().unwrap_or_default()),
        ("parts", parts.len().min(6)),
        ("direct", usize::from(direct)),
        (
            "report_last",
            usize::from(words.last().is_some_and(|w| REPORT.contains(w))),
        ),
        ("report_close", usize::from(close)),
        ("emphasis", usize::from(emphasis(&parts))),
        ("joined", joined),
        ("perceive", usize::from(perceive)),
        ("quoted", usize::from(source.contains(['“', '”', '‘', '"']))),
    ]
    .into_iter()
    .map(|(k, n)| (format!("d:{k}"), n as f64))
    .collect()
}

pub(super) fn applicable(task: &str, x: &BTreeMap<String, f64>, words: &[&str]) -> bool {
    let mixed = x["d:persons"] > 1.0 || words.contains(&"you");
    x["d:repeat"] >= 2.0 && x["d:emphasis"] == 0.0 && (task == "mixed") == mixed
}

#[cfg(test)]
mod tests {
    use super::*;
    fn route(s: &str) -> Option<&'static str> {
        let lower = s.to_ascii_lowercase();
        let words: Vec<_> = lower
            .split(|c: char| !c.is_ascii_lowercase())
            .filter(|w| !w.is_empty())
            .collect();
        let x = context(s, &words);
        ["subject", "mixed"]
            .into_iter()
            .find(|k| applicable(k, &x, &words))
    }

    #[test]
    fn distinguishes_actors_and_emphatic_repetition() {
        assert_eq!(route("I sat down and I listened."), Some("subject"));
        assert_eq!(route("I sat down. She smiled. I listened."), Some("mixed"));
        assert_eq!(route("I know what you think I did."), Some("mixed"));
        for text in [
            "I came. I saw. I conquered.",
            "She knew it. She knew it all.",
            "He stopped and she went on.",
            "I... I... I...",
        ] {
            assert_eq!(route(text), None, "{text}");
        }
    }

    #[test]
    fn quote_and_conjunction_features() {
        let x = context(
            "“Wait,” she said, and she turned.",
            &["wait", "she", "said", "and", "she", "turned"],
        );
        assert_eq!(x["d:report_close"], 1.0);
        assert_eq!(x["d:joined"], 1.0);
        assert_eq!(x["d:direct"], 1.0);
        assert_eq!(x["d:repeat"], 2.0);
    }
}
