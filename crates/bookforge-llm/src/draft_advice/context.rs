use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize, Debug)]
pub struct Frame {
    pub anchor: String,
    pub features: [u8; 10],
}

fn class(w: &str) -> u8 {
    match w {
        "" => 0,
        "i" | "we" => 1,
        "he" | "she" | "they" | "you" => 2,
        "it" | "this" | "that" | "these" | "those" => 3,
        "my" | "your" | "his" | "her" | "our" | "their" | "its" => 4,
        "a" | "an" | "the" => 5,
        "can" | "could" => 6,
        "would" | "might" | "should" | "may" | "will" | "must" => 7,
        "am" | "are" | "is" | "were" | "was" | "be" | "been" | "being" => 8,
        "had" | "have" | "has" => 9,
        "not" | "never" | "no" | "cannot" | "nothing" | "t" => 10,
        "as" | "if" | "though" | "when" | "than" | "because" | "while" => 11,
        "what" | "who" | "where" | "which" | "how" | "why" => 12,
        "and" | "but" | "or" | "so" | "yet" => 13,
        "at" | "on" | "in" | "with" | "by" | "from" | "into" | "over" | "through" | "without"
        | "for" | "of" | "under" => 14,
        "to" => 15,
        "me" | "him" | "us" | "them" => 16,
        "said" | "says" | "asked" | "replied" | "whispered" | "told" => 17,
        "feel" | "felt" | "seem" | "seemed" | "look" | "looked" | "looks" | "sound" | "sounded" => {
            18
        }
        "want" | "wanted" | "like" | "need" | "know" | "knew" | "think" | "thought" => 19,
        "one" | "two" | "three" | "once" | "more" | "less" | "most" | "much" | "many" => 20,
        "do" | "did" | "does" => 21,
        "then" | "now" | "still" | "already" | "really" | "just" | "even" | "only" | "very" => 22,
        "there" | "here" | "away" | "up" | "out" | "back" | "down" => 23,
        _ if w.ends_with("ing") => 24,
        _ if w.ends_with("ed") => 25,
        _ if w.ends_with("ly") => 26,
        _ => 27,
    }
}

fn trigger(w: &str, next: &str) -> Option<(&'static str, usize)> {
    Some(match w {
        "hear" | "heard" | "saw" | "see" | "felt" | "feel" | "noticed" | "watched" => ("sense", 1),
        "smile" | "smiled" | "smiling" | "laughed" | "laugh" | "nodded" | "nod" | "grinned"
        | "grin" | "shrugged" | "shrug" | "sigh" | "sighed" | "frowned" => ("gesture", 1),
        "like" => ("simile", 1),
        "as" if matches!(next, "if" | "though") => ("simile", 2),
        "just" | "even" | "only" | "still" | "almost" | "already" | "really" => ("focus", 1),
        "his" | "her" | "my" | "your" | "their" | "our"
            if matches!(
                next,
                "eyes"
                    | "eye"
                    | "head"
                    | "face"
                    | "hands"
                    | "hand"
                    | "mouth"
                    | "hair"
                    | "feet"
                    | "arms"
                    | "arm"
                    | "body"
                    | "heart"
                    | "back"
                    | "voice"
                    | "fingers"
                    | "throat"
                    | "chest"
                    | "shoulder"
                    | "neck"
                    | "lips"
                    | "nose"
                    | "ears"
                    | "teeth"
                    | "breath"
            ) =>
        {
            ("owner", 2)
        }
        "said" | "asked" | "replied" | "answered" | "whispered" => ("speech", 1),
        "but" | "and" | "well" | "oh" => ("opening", 1),
        _ => return None,
    })
}

fn signature(words: &[&str], i: usize, size: usize, text: &str) -> [u8; 10] {
    let at = |j: usize| words.get(j).map_or(0, |w| class(w));
    let j = i + size;
    let left = &words[i.saturating_sub(5)..i];
    let subject = left
        .iter()
        .rev()
        .find(|w| matches!(class(w), 1..=3))
        .copied();
    let agreement = match (subject, words[i]) {
        (Some("i"), "my")
        | (Some("we"), "our")
        | (Some("he"), "his")
        | (Some("she"), "her")
        | (Some("they"), "their")
        | (Some("you"), "your") => 1,
        (Some(_), "my" | "his" | "her" | "your" | "our" | "their") => 2,
        _ => 0,
    };
    [
        at(i.wrapping_sub(1)),
        at(j),
        at(i.wrapping_sub(2)),
        at(j + 1),
        u8::from(i <= 1) + 2 * u8::from(words.len() - j <= 1),
        u8::from(text.starts_with(['“', '‘', '"', '\'', '—'])),
        u8::from(text.contains('?')) + 2 * u8::from(text.contains('!')),
        u8::from(left.iter().any(|w| class(w) == 10)),
        match words.len() {
            0..=7 => 0,
            8..=16 => 1,
            17..=35 => 2,
            _ => 3,
        },
        agreement,
    ]
}

pub fn frames(text: &str) -> BTreeMap<&'static str, Frame> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    let tokens = lower
        .split(|c: char| !c.is_ascii_lowercase())
        .filter(|w| !w.is_empty())
        .take(251)
        .collect::<Vec<_>>();
    let mut frames = BTreeMap::new();
    if !(4..=250).contains(&tokens.len()) {
        return frames;
    }

    let mut seen = std::collections::BTreeSet::new();
    for (i, &w) in tokens.iter().enumerate() {
        let next = tokens.get(i + 1).copied().unwrap_or_default();
        let Some((key, size)) = trigger(w, next) else {
            continue;
        };
        if key == "opening" && i > 0 {
            continue;
        }
        if key == "speech"
            && (!matches!(
                i.checked_sub(1).map(|j| tokens[j]),
                Some("i" | "she" | "he" | "we" | "they")
            ) || !text.contains(['”', '’', '"', '\'']))
        {
            continue;
        }
        if !seen.insert(key) {
            frames.remove(key);
            continue;
        }
        let anchor = tokens[i + size - 1].to_owned();
        frames.insert(
            key,
            Frame {
                anchor,
                features: signature(&tokens, i, size, text),
            },
        );
    }
    frames
}

#[derive(serde::Deserialize)]
struct Library {
    distance: [u16; 10],
    radius: u16,
    minimum: usize,
    threshold: f64,
    lift: f64,
    tasks: BTreeMap<String, BTreeMap<String, Vec<[u16; 13]>>>,
}
static CASES: std::sync::LazyLock<Library> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../data/context-v1.json"))
        .expect("validated translation cases")
});

#[derive(Serialize, Debug)]
pub struct Decision {
    pub task: &'static str,
    pub anchor: String,
    pub neighbors: usize,
    pub authors: usize,
    pub score: f64,
    pub baseline: f64,
    pub hint: Option<&'static str>,
}

fn retrieve(task: &'static str, frame: Frame) -> Option<Decision> {
    let cases = CASES.tasks.get(task)?.get(&frame.anchor)?;
    let mut groups = [0_u64; 14];
    let (mut positive, mut total, mut weighted, mut mass, mut neighbors) =
        (0_u64, 0_u64, 0_u64, 0_u64, 0_usize);
    for row in cases {
        let n = u64::from(row[12]);
        let y = u64::from(row[11]);
        positive += n * y;
        total += n;
        let distance: u16 = frame
            .features
            .iter()
            .enumerate()
            .filter_map(|(i, &v)| (u16::from(v) != row[i]).then_some(CASES.distance[i]))
            .sum();
        if distance > CASES.radius {
            continue;
        }
        let weight = u64::from(CASES.radius + 1 - distance).pow(2) * n;
        mass += weight;
        weighted += weight * y;
        groups[usize::from(row[10])] += weight;
        neighbors += n as usize;
    }
    let authors = groups.iter().filter(|v| **v > 0).count();
    let stable = neighbors >= CASES.minimum
        && authors >= 3
        && groups.into_iter().max().unwrap_or(0) * 5 <= mass * 3;
    let baseline = (positive + 1) as f64 / (total + 2) as f64;
    let score = if stable {
        (weighted as f64 + 96. * baseline) / (mass + 96) as f64
    } else {
        baseline
    };
    let hint = if stable && score >= CASES.threshold && score >= baseline + CASES.lift {
        advice(task, &frame.anchor)
    } else {
        None
    };
    Some(Decision {
        task,
        anchor: frame.anchor,
        neighbors,
        authors,
        score,
        baseline,
        hint,
    })
}

pub fn decisions(text: &str) -> Vec<Decision> {
    frames(text)
        .into_iter()
        .filter_map(|(task, f)| retrieve(task, f))
        .collect()
}

pub(super) fn hint(text: &str) -> Option<&'static str> {
    decisions(text)
        .into_iter()
        .filter(|d| d.hint.is_some())
        .max_by(|a, b| (a.score - a.baseline).total_cmp(&(b.score - b.baseline)))?
        .hint
}

fn advice(task: &str, anchor: &str) -> Option<&'static str> {
    match (task, anchor) {
        ("focus", "only") => Some("Уточни, к чему относится only."),
        ("simile", "like") => Some("Сравнение с like? Сохрани образ."),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn evidence_and_constants_are_bounded() {
        assert_eq!(CASES.tasks.len(), 2);
        assert!(decisions("He felt the cold water.").is_empty());
        for (task, anchors) in &CASES.tasks {
            for (key, cases) in anchors {
                assert!(advice(task, key).is_some());
                assert!(
                    cases
                        .iter()
                        .all(|row| row[10] < 14 && row[11] < 2 && row[12] > 0)
                );
            }
        }
        let sample = retrieve(
            "focus",
            Frame {
                anchor: "only".to_owned(),
                features: [255; 10],
            },
        )
        .unwrap();
        assert_eq!(sample.neighbors, 0);
        assert_eq!(sample.score, sample.baseline);
        assert!(sample.hint.is_none());
    }
    #[test]
    fn separates_owner_and_abstains_on_repetition() {
        assert_eq!(frames("He brushed his hair.")["owner"].features[9], 1);
        assert_eq!(frames("He brushed her hair.")["owner"].features[9], 2);
        assert!(!frames("She saw his face and heard his voice.").contains_key("sense"));
        assert!(frames("She saw him.").is_empty());
        assert_eq!(
            frames("He moved as though asleep.")["simile"].anchor,
            "though"
        );
    }
}
