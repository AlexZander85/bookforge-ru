use super::{Evidence, MORPH, PROFILES, Profile, Sense, Spec, analyze, clause, tokens};
use crate::idiom_allusion_radar::{idiom_labels, local_matches, occurrences};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
    sync::LazyLock,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    Stable,
    Context,
    Wordplay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reading {
    Standard,
    Literal,
    Figurative,
    Uncertain,
    Wordplay,
}

struct Entry {
    label: &'static str,
    policy: Policy,
    usual: &'static str,
    profile: Option<Profile>,
}

impl Entry {
    fn profile(&self) -> Option<&Profile> {
        self.profile
            .as_ref()
            .or_else(|| PROFILES.iter().find(|p| p.spec.label == self.label))
    }
}

fn domain(words: &str) -> HashSet<String> {
    words
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect()
}

static INDEX: LazyLock<BTreeMap<String, Entry>> = LazyLock::new(|| {
    let labels: BTreeMap<_, _> = idiom_labels().collect();
    let mut index = BTreeMap::new();
    for line in include_str!("../../data/idiom-spectrum.tsv")
        .lines()
        .skip(1)
    {
        let mut fields = line.split('\t');
        let [label, kind, literal, figurative, left, right] =
            std::array::from_fn(|_| fields.next().expect("idiom fields"));
        let policy = match kind {
            "stable" => Policy::Stable,
            "context" => Policy::Context,
            "wordplay" => Policy::Wordplay,
            _ => panic!("invalid idiom policy"),
        };
        let profile = (literal != "-").then(|| Profile {
            spec: Spec {
                label: label.into(),
                literal: literal.into(),
                figurative: figurative.into(),
                neutral: format!("{literal} или {figurative}?"),
                physical: String::new(),
                r#abstract: String::new(),
                lwords: left.into(),
                fwords: right.into(),
            },
            direct: None,
            domains: [domain(left), domain(right)],
        });
        let item = Entry {
            label,
            policy,
            profile,
            usual: labels[label],
        };
        assert_eq!(policy == Policy::Stable, item.profile().is_none());
        assert!(index.insert(label.to_ascii_lowercase(), item).is_none());
    }
    assert_eq!(labels.len(), index.len());
    index
});

pub fn policy(label: &str) -> Option<Policy> {
    INDEX.get(&label.to_ascii_lowercase()).map(|e| e.policy)
}

pub fn contextual(label: &str) -> bool {
    matches!(policy(label), Some(Policy::Context | Policy::Wordplay))
}

#[derive(Serialize, Debug)]
pub struct Decision {
    pub label: &'static str,
    pub policy: Policy,
    pub sense: Reading,
    pub hint: String,
    pub occurrences: usize,
    pub conflict: bool,
    pub structural: bool,
    pub semantic: bool,
    pub dependency: bool,
    pub reference: bool,
    pub play_marker: bool,
    pub image_echo: bool,
}

fn explicit_play(context: &str) -> bool {
    [
        "pun intended",
        "pardon the pun",
        "excuse the pun",
        "forgive the pun",
        "in both senses",
        "in more ways than one",
        "literally and figuratively",
        "figuratively and literally",
        "both literally and",
        "double meaning",
        "double entendre",
    ]
    .iter()
    .any(|phrase| context.contains(phrase))
}

fn grammar(label: &str, l: &str, r: &str) -> [bool; 2] {
    let before = |words: &[&str]| words.iter().any(|w| l.ends_with(&format!(" {w}")));
    let after = |words: &[&str]| words.iter().any(|w| r.starts_with(&format!("{w} ")));
    let figurative = match label {
        "rocket science" => before(&[
            "not",
            "not exactly",
            "isn t",
            "wasn t",
            "ain t",
            "hardly",
            "not really",
        ]),
        "a lot on my plate" => before(&[
            "a lot",
            "too much",
            "enough",
            "plenty",
            "more",
            "work",
            "problems",
            "so much",
            "much",
            "a ton",
            "a full workload",
        ]),
        "pull someone's leg" | "pulling someone's leg" => {
            before(&[
                "just",
                "only",
                "you re just",
                "are you",
                "must be",
                "you are",
                "you re",
                "you were",
            ]) && !after(&["free", "in", "out", "up", "down", "off", "from"])
        }
        "circle back" => {
            after(&[
                "to the issue",
                "to the question",
                "to the point",
                "to that",
                "to this",
                "on that",
                "with you",
                "later",
                "to you",
                "to what",
                "to a certain message",
                "to our",
                "to it",
                "to my question",
                "to your question",
            ]) || before(&["conversation", "discussion", "speaker", "topic"])
        }
        "bottom line" => {
            (after(&["is", "was", "here", "for us"])
                || before(&["what s", "that s", "hurt", "hurts"]))
                && !r
                    .split_whitespace()
                    .any(|w| matches!(w, "longer" | "shorter" | "thicker" | "parallel" | "curved"))
        }
        "point of no return" => before(&[
            "cross the",
            "cross that",
            "past the",
            "beyond the",
            "hit the",
            "s the",
            "seemed the",
            "reached the",
        ]),
        "a step too far" => before(&["it was", "be", "going", "went", "taken"]),
        "take a toll" => {
            after(&["on"])
                || before(&[
                    "has",
                    "have",
                    "had",
                    "it",
                    "stress",
                    "shortages",
                    "sessions",
                ])
        }
        "with extreme prejudice" => before(&[
            "evicted",
            "terminate",
            "terminated",
            "dismantled it",
            "eliminated",
            "kill",
            "killed",
            "destroyed",
        ]),
        "top brass" => {
            before(&["s", "military", "company", "corporate", "pentagon"])
                || after(&["of the company", "for a meeting"])
        }
        "blowback" => {
            before(&[
                "some",
                "intense",
                "the political",
                "faced",
                "expected",
                "expecting",
                "underestimated the",
            ]) || after(&["from", "relating to"])
        }
        "read the room" => {
            l.trim().is_empty()
                || before(&[
                    "hasn t",
                    "couldn t",
                    "can t",
                    "should",
                    "able to",
                    "capable of",
                ])
        }
        "rock the boat" => before(&[
            "not",
            "don t",
            "going to",
            "afraid of",
            "scared of",
            "want to",
        ]),
        "keep tabs on" => after(&[
            "you",
            "him",
            "her",
            "them",
            "us",
            "me",
            "someone",
            "my",
            "his",
            "anything",
            "the company",
            "the team",
            "important",
        ]),
        "go through the motions" => {
            after(&["of life", "of the day", "of doing", "of giving"])
                || before(&["just", "simply", "merely", "only"])
        }
        "make ends meet" => before(&["to", "couldn t", "can t", "barely", "hardly", "struggle to"]),
        "last straw" => before(&[
            "was the",
            "s the",
            "is the",
            "became the",
            "be the",
            "as the",
        ]),
        "pinch of salt" => before(&[
            "take it with a",
            "take that with a",
            "taken with a",
            "take this with a",
        ]),
        "come to a head" => before(&["things", "tension", "situation", "all", "crisis"]),
        "see eye to eye" => after(&["with", "on", "about"]),
        "rub someone the wrong way" => before(&["something", "he", "she", "that", "it", "might"]),
        "stand down" => after(&[
            "as chairman",
            "as leader",
            "from office",
            "as president",
            "as minister",
        ]),
        "pull strings" => after(&["of power", "behind the scenes", "to get", "to arrange"]),
        "silver lining" => {
            before(&[
                "find a",
                "there s a",
                "always a",
                "has a",
                "one",
                "the only",
            ]) || after(&["to this", "to the crisis"])
        }
        "burn bridges" => before(&["don t", "never", "not to", "want to"]),
        "dodge a bullet" => {
            before(&["really", "just", "we", "you", "they", "i"]) && r.trim().is_empty()
        }
        "draw a blank" => before(&[
            "memory",
            "mind",
            "remember",
            "asked",
            "just",
            "completely",
            "still",
        ]),
        "double down" => after(&["on", "in a tweet", "in an interview"]),
        "get wind of" => after(&[
            "what",
            "the plan",
            "the news",
            "it",
            "this",
            "the story",
            "the deal",
            "his plan",
            "their plans",
            "the talks",
            "these",
            "their",
            "the investigation",
            "his visit",
            "my song",
            "our",
        ]),
        "come to terms with" => after(&[
            "how",
            "what",
            "the fact",
            "his death",
            "her death",
            "the loss",
            "the idea",
            "myself",
            "his identity",
            "her identity",
            "the magnitude",
            "this realization",
            "reality",
            "his loss",
        ]),
        "out of one's depth" => before(&[
            "way",
            "so",
            "completely",
            "totally",
            "a bit",
            "felt",
            "feel",
        ]),
        "long shot" => before(&[
            "it s",
            "it was",
            "seemed like",
            "it is",
            "of",
            "it might be",
            "it may be",
        ]),
        "wake-up call" => after(&["for us", "for the industry", "for everyone", "for society"]),
        "on the nose" => before(&["too", "a bit", "kinda", "a little", "pretty", "right"]),
        "poison pill" => after(&["strategy", "clause", "defense", "defence", "provision"]),
        "take point" | "take point on" => after(&[
            "on deciding",
            "on managing",
            "on planning",
            "on this project",
            "on organizing",
        ]),
        "end of the day" => after(&[
            "what matters",
            "it s really",
            "the truth",
            "all that matters",
        ]),
        "in the clear" | "we're in the clear" => after(&["of suspicion", "of all charges"]),
        "time flies" => after(&["when you re having fun", "when we re having fun"]),
        "let the cat out" | "cat out of the bag" => after(&["about", "on the surprise"]),
        _ => false,
    };
    let literal = match label {
        "stand down" => {
            before(&["order to", "ordered to", "troops", "soldiers"])
                || l.split_whitespace().any(|w| {
                    matches!(
                        w,
                        "fleet" | "troops" | "dreadnoughts" | "soldiers" | "warships"
                    )
                })
        }
        "rocket science" => {
            before(&[
                "study",
                "studied",
                "studying",
                "teach",
                "teaching",
                "rudimentary",
            ]) || after(&["of the", "degree", "course", "department"])
        }
        "twist someone's arm" => {
            after(&["behind", "until", "harder", "more", "back"])
                || before(&["still", "grabbed and"])
        }
        "point of no return" => after(&["on the flight", "for fuel"]),
        "read the room" => after(&["number", "sign", "label"]),
        "keep tabs on" => after(&["the browser", "the screen"]),
        "pull someone's leg" | "pulling someone's leg" => after(&[
            "free", "in", "out", "up", "down", "off", "from", "toward", "back",
        ]),
        "circle back" => after(&[
            "to the camp",
            "to the house",
            "toward",
            "towards",
            "through",
            "down the road",
            "to the ship",
            "to my locker",
            "over the",
            "to the airport",
        ]),
        "a lot on my plate" => before(&[
            "pushing around",
            "food",
            "crumbs",
            "cake",
            "eggs",
            "bread",
            "meat",
            "dinner",
            "fish",
            "rice",
            "potatoes",
            "leftovers",
        ]),
        "end of the day" => after(&[
            "the sun",
            "when the sun",
            "we went home",
            "at sunset",
            "after sunset",
        ]),
        "long shot" => {
            after(&["of the", "of a", "of her", "of him", "with the rifle"])
                && before(&["camera", "filmed", "in", "took"])
        }
        "in the clear" | "we're in the clear" => {
            before(&["sent", "transmit", "transmitted", "broadcast"])
                || after(&["sky", "air", "water", "blue", "glass"])
        }
        "take point" | "take point on" => after(&["with a rifle", "in the patrol", "up the trail"]),
        "pinch of salt" => before(&[
            "add a",
            "added a",
            "stir in a",
            "sprinkle a",
            "season with a",
        ]),
        "bottom line" => {
            after(&["of the page", "of the chart", "of the screen"])
                || r.split_whitespace()
                    .any(|w| matches!(w, "longer" | "shorter" | "thicker" | "parallel" | "curved"))
        }
        _ => false,
    };
    [literal, figurative]
}

static WITNESSES: LazyLock<BTreeMap<String, Vec<String>>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../data/idiom-witnesses.json"))
        .expect("reviewed bilingual witnesses")
});

fn marker(s: &str, span: &Range<usize>, next: &str) -> bool {
    let before = &s[..span.start];
    let after = &s[span.end..];
    let context = before
        .chars()
        .rev()
        .take(64)
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>()
        + " "
        + &after.chars().take(96).collect::<String>();
    let single = occurs_alone(&context);
    let cue = tokens(&context.to_ascii_lowercase()).join(" ");
    explicit_play(&cue)
        || (single
            && explicit_play(
                &tokens(
                    &next
                        .chars()
                        .take(56)
                        .collect::<String>()
                        .to_ascii_lowercase(),
                )
                .join(" "),
            ))
}

fn occurs_alone(s: &str) -> bool {
    s.chars().filter(|c| c.is_alphabetic()).count() <= 36
}

fn evidence(
    entry: &Entry,
    profile: &Profile,
    s: &str,
    span: Range<usize>,
    syntax: bool,
) -> Evidence {
    let Some(m) = MORPH.as_ref() else {
        return Evidence::default();
    };
    let mut ev = analyze(profile, s, span.clone(), m, None, syntax);
    if profile.direct.is_none() {
        let (left, right) = clause(s, span);
        let left = left.to_ascii_lowercase();
        let right = right.to_ascii_lowercase();
        let before = tokens(&left);
        let after = tokens(&right);
        let l = &before[before.len().saturating_sub(6)..];
        let r = &after[..after.len().min(6)];
        ev.direct = grammar(
            entry.label,
            &format!(" {}", l.join(" ")),
            &format!("{} ", r.join(" ")),
        );
        for (side, words) in profile.domains.iter().enumerate() {
            let adjacent = l.last().into_iter().chain(r.first());
            if adjacent.into_iter().any(|w| words.contains(*w)) {
                ev.direct[side] = true;
            }
        }
    }
    if WITNESSES.contains_key(entry.label)
        && !ev.direct[0]
        && ev.field[0] == 0
        && (ev.field[1] > 0
            || matches!(
                entry.label,
                "keep tabs on"
                    | "make ends meet"
                    | "read between the lines"
                    | "get wind of"
                    | "run of the mill"
                    | "keep at bay"
                    | "in the loop"
                    | "see eye to eye"
                    | "rub someone the wrong way"
                    | "save face"
                    | "go off the rails"
            ))
    {
        ev.reference[1] = true;
    }
    ev
}

fn image_echo(profile: &Profile, s: &str, span: &Range<usize>, next: &str) -> bool {
    let Some(m) = MORPH.as_ref() else {
        return false;
    };
    let key = |w: &str| {
        w.len() >= 4
            && !matches!(
                w,
                "this"
                    | "that"
                    | "your"
                    | "their"
                    | "they"
                    | "from"
                    | "into"
                    | "have"
                    | "were"
                    | "with"
                    | "what"
                    | "someone"
                    | "about"
                    | "over"
                    | "when"
                    | "there"
                    | "went"
                    | "been"
                    | "will"
            )
    };
    let parts: HashSet<_> = m
        .en_lemmas(&s[span.clone()])
        .into_iter()
        .filter(|w| key(w))
        .collect();
    let tail = s[span.end..].chars().take(96).collect::<String>()
        + " "
        + &next.chars().take(80).collect::<String>();
    let words = m.en_lemmas(&tail);
    let repeated = words.iter().any(|w| parts.contains(w));
    let physical = words.iter().any(|w| profile.domains[0].contains(w));
    repeated && physical
}

fn classify(entry: &'static Entry, text: &str, syntax: bool) -> Option<Decision> {
    let mut result = Decision {
        label: entry.label,
        policy: entry.policy,
        sense: Reading::Standard,
        hint: String::new(),
        occurrences: 0,
        conflict: false,
        structural: false,
        semantic: false,
        dependency: false,
        reference: false,
        play_marker: false,
        image_echo: false,
    };
    let sentences = MORPH.as_ref()?.split_sentences_en(text);
    for (i, s) in sentences.iter().enumerate() {
        let next = sentences.get(i + 1).map_or("", String::as_str);
        for span in occurrences(s, entry.label) {
            let mark = marker(s, &span, next);
            let sense = if let Some(p) = entry.profile() {
                let ev = evidence(entry, p, s, span.clone(), syntax);
                let (reading, conflict) = ev.decide();
                result.structural |= ev.direct.contains(&true);
                result.dependency |= ev.dependency.contains(&true);
                result.semantic |= ev.field != [0, 0];
                result.reference |= ev.reference.contains(&true);
                result.conflict |= conflict;
                let tail = format!(
                    "{} {}",
                    s[span.end..].chars().take(80).collect::<String>(),
                    next.chars().take(60).collect::<String>()
                )
                .to_ascii_lowercase();
                let echo = entry.policy == Policy::Wordplay
                    && ((entry.label == "out of the woods"
                        && conflict
                        && (tail.contains("see them") || tail.contains("see the trees")))
                        || (entry.label == "break a leg"
                            && (tail.contains("confused")
                                || tail.contains("which leg")
                                || tail.contains("whose leg")))
                        || (entry.label == "dodge a bullet"
                            && ((ev.direct[1]
                                && next.to_ascii_lowercase().starts_with("a ")
                                && next.to_ascii_lowercase().contains("bullet"))
                                || tail.contains("because a bullet")
                                || tail.contains("because the bullet")))
                        || (entry.label == "reinvent the wheel"
                            && (tail.contains("that wheel") || tail.contains("this wheel"))
                            && (tail.contains("part")
                                || tail.contains("turn")
                                || tail.contains("spoke")))
                        || (entry.label == "fall from grace" && repeated_from(&tail))
                        || ((ev.direct[1] || ev.field[1] > 0 || ev.reference[1])
                            && !next
                                .to_ascii_lowercase()
                                .contains(&s[span.clone()].to_ascii_lowercase())
                            && image_echo(p, s, &span, next)));
                result.image_echo |= echo;
                match reading {
                    Sense::Literal => Reading::Literal,
                    Sense::Figurative => Reading::Figurative,
                    Sense::Uncertain => Reading::Uncertain,
                }
            } else {
                Reading::Standard
            };
            result.play_marker |= mark;
            if result.occurrences == 0 {
                result.sense = sense;
            } else if result.sense != sense {
                result.conflict = true;
                result.sense = Reading::Uncertain;
            }
            result.occurrences += 1;
        }
    }
    if result.occurrences == 0 {
        return None;
    }
    if result.play_marker || result.image_echo {
        result.sense = Reading::Wordplay;
    }
    result.hint = match (result.sense, entry.profile()) {
        (Reading::Wordplay, _) if entry.label == "fall from grace" => {
            "Сохрани параллелизм и оба смысла падения — утрату благодати и падение с высоты.".into()
        }
        (Reading::Wordplay, _) if entry.label == "reinvent the wheel" => {
            "Сохрани двойной смысл и именно колесо, без замены на велосипед.".into()
        }
        (Reading::Wordplay, _) if entry.label == "break a leg" => {
            "Свяжи пожелание удачи с буквальным «сломать ногу» в ответе.".into()
        }
        (Reading::Wordplay, _) if entry.label == "out of the woods" => {
            "Сохрани образ леса и смысл выхода из опасности.".into()
        }
        (Reading::Wordplay, Some(p)) => format!(
            "Сохрани игру «{}» / «{}» без пояснений.",
            p.spec.literal, p.spec.figurative
        ),
        (Reading::Wordplay, None) => "Сохрани игру слов и исходный образ без пояснений.".into(),
        (Reading::Literal, Some(p)) => p.spec.literal.clone(),
        (Reading::Figurative, Some(p)) => p.spec.figurative.clone(),
        (Reading::Uncertain, Some(p)) => p.spec.neutral.clone(),
        _ => entry.usual.to_string(),
    };
    let lower = text.to_ascii_lowercase();
    if result.sense != Reading::Wordplay && result.occurrences == 1 {
        if entry.label == "long shot"
            && (lower.contains("not by a long shot") || lower.contains("not even by a long shot"))
        {
            result.sense = Reading::Figurative;
            result.structural = true;
            result.hint = "В отрицании — «далеко не», «отнюдь не».".into();
        }
        if entry.label == "save face"
            && ["lose face", "loses face", "lost face", "losing face"]
                .iter()
                .any(|s| lower.contains(s))
        {
            result.hint = "Потерять лицо, лишиться уважения.".into();
        }
    }
    Some(result)
}

fn repeated_from(text: &str) -> bool {
    let words = tokens(text);
    words
        .windows(2)
        .any(|pair| pair[0] == "from" && matches!(pair[1], "orbit" | "heaven" | "space" | "above"))
}

pub fn callback(previous: &str, text: &str) -> Option<bookforge_core::style::WordplayAllusion> {
    let lower = text.to_ascii_lowercase();
    if lower.trim_start().starts_with("from grace")
        && repeated_from(&lower)
        && matches!(
            tokens(&previous.to_ascii_lowercase()).last().copied(),
            Some("fell" | "fall" | "fallen" | "falling")
        )
    {
        return Some(bookforge_core::style::WordplayAllusion {
            source: "fall from grace".into(),
            kind: Some("перекличка".into()),
            ru_guidance: Some(
                "Свяжи обрывки фразы общим образом падения — с высоты и нравственного.".into(),
            ),
        });
    }
    if !explicit_play(&lower)
        && ![
            "confused",
            "which leg",
            "whose leg",
            "literally",
            "pun",
            "what do you mean",
        ]
        .iter()
        .any(|w| lower.contains(w))
    {
        return None;
    }
    let readings = scan(previous, super::EMBEDDED);
    if readings.len() != 1 {
        return None;
    }
    let setup = &readings[0];
    if setup.policy != Policy::Wordplay {
        return None;
    }
    let answer = resolve(text, setup.label);
    let guidance = match answer {
        Some(d) if d.sense == Reading::Wordplay => d.hint,
        None if explicit_play(&lower)
            && lower.len() <= 56
            && scan(text, super::EMBEDDED).is_empty() =>
        {
            "Сохрани образ и второй смысл в соседних репликах.".into()
        }
        _ => return None,
    };
    Some(bookforge_core::style::WordplayAllusion {
        source: setup.label.into(),
        kind: Some("перекличка".into()),
        ru_guidance: Some(guidance),
    })
}

pub fn resolve(text: &str, label: &str) -> Option<Decision> {
    classify(
        INDEX.get(&label.to_ascii_lowercase())?,
        text,
        super::EMBEDDED,
    )
}

pub fn best(text: &str, syntax: bool) -> Option<Decision> {
    scan(text, syntax)
        .into_iter()
        .min_by_key(|d| match d.sense {
            Reading::Wordplay => 0,
            Reading::Literal | Reading::Figurative => 1,
            Reading::Uncertain => 2,
            Reading::Standard => 3,
        })
}

pub fn scan(text: &str, syntax: bool) -> Vec<Decision> {
    let mut matches: Vec<_> = local_matches(text)
        .filter(|(_, cat, _)| *cat == "idiom")
        .flat_map(|(label, _, _)| occurrences(text, label).map(move |span| (span, label)))
        .collect();
    // Equal spans can have distinct dictionary images. Prefer the actual wording.
    matches.sort_by_key(|(span, label)| {
        (
            std::cmp::Reverse(span.len()),
            !text[span.clone()].eq_ignore_ascii_case(label),
        )
    });
    let mut spans = Vec::<Range<usize>>::new();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (span, label) in matches {
        if spans
            .iter()
            .any(|other| other.start < span.end && span.start < other.end)
        {
            continue;
        }
        spans.push(span);
        if seen.insert(label)
            && let Some(rule) = INDEX.get(&label.to_ascii_lowercase())
            && let Some(r) = classify(rule, text, syntax)
        {
            out.push(r);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_rule_has_one_policy_and_contexts_have_both_readings() {
        assert_eq!(INDEX.len(), 421);
        assert_eq!(
            INDEX
                .values()
                .filter(|e| e.policy == Policy::Stable)
                .count(),
            56
        );
        for (label, _) in idiom_labels() {
            let rule = &INDEX[&label.to_ascii_lowercase()];
            assert_eq!(rule.label, label);
            if let Some(p) = rule.profile() {
                assert_ne!(p.spec.literal, p.spec.figurative);
                assert!(p.domains.iter().all(|s| s.len() >= 3));
            }
        }
    }

    #[test]
    fn new_senses_can_decline_and_do_not_leak_between_sentences() {
        use Reading::*;
        for (text, want) in [
            ("We take it for granted.", Standard),
            ("She asked us to circle back to the issue.", Figurative),
            ("It isn't rocket science.", Figurative),
            ("The chef put food on my plate.", Literal),
            ("I have enough on my plate.", Figurative),
            ("There was a silver lining.", Uncertain),
            (
                "The reef was under the tip of the iceberg, near the ship and sea.",
                Literal,
            ),
            ("The bottom line is simple.", Figurative),
            ("He pulled my leg free.", Literal),
            ("He was just pulling my leg.", Figurative),
            ("He stood in the dark. She was kept in the dark.", Uncertain),
            ("They gave us the green light.", Figurative),
            ("She studied rocket science. No pun intended.", Wordplay),
        ] {
            let list = scan(text, super::super::EMBEDDED);
            assert_eq!(list.len(), 1, "{text}: {list:?}");
            assert_eq!(list[0].sense, want, "{text}: {list:?}");
        }
    }

    #[test]
    fn parallel_tail_and_literal_reinterpretation() {
        let a = resolve("From grace. From orbit.", "fall from grace").unwrap();
        assert_eq!(a.sense, Reading::Wordplay);
        assert!(callback("We fell.", "From grace. From orbit.").is_some());
        assert!(callback("We fell.", "From grace alone.").is_none());
        let b = resolve("The dreadnoughts refused to stand down.", "stand down").unwrap();
        assert_eq!(b.sense, Reading::Literal);
        assert_eq!(
            resolve("He decided to stand down as chairman.", "stand down")
                .unwrap()
                .sense,
            Reading::Figurative
        );
        assert_eq!(
            resolve(
                "They reinvented the wheel and made it part of their bodies. That wheel turned.",
                "reinvent the wheel"
            )
            .unwrap()
            .sense,
            Reading::Wordplay
        );
    }

    #[test]
    fn exact_wording_beats_equal_spans() {
        for (s, label) in [
            ("He ate humble pie.", "eat humble pie"),
            ("She ate crow.", "eat crow"),
            ("Watch your six!", "watch your six"),
            ("We were operating in the red.", "operating in the red"),
            ("It cost an arm and a leg.", "cost an arm and a leg"),
        ] {
            let ds = scan(s, false);
            assert_eq!(ds.len(), 1, "{s} {ds:?}");
            assert_eq!(ds[0].label, label);
        }
    }

    #[test]
    fn local_frames_override_ambiguous_dictionary_headings() {
        for (text, key, want) in [
            (
                "The bottom line is obviously longer.",
                "bottom line",
                Reading::Literal,
            ),
            (
                "Take it with a pinch of salt.",
                "pinch of salt",
                Reading::Figurative,
            ),
            (
                "She added a pinch of salt.",
                "pinch of salt",
                Reading::Literal,
            ),
            (
                "They made a difference.",
                "make a difference",
                Reading::Standard,
            ),
            (
                "I tried to keep tabs on you.",
                "keep tabs on",
                Reading::Figurative,
            ),
            (
                "She said to break a leg? he asked, confused.",
                "break a leg",
                Reading::Wordplay,
            ),
            (
                "I'm not out of the woods, I just can't see them.",
                "out of the woods",
                Reading::Wordplay,
            ),
            (
                "You dodged a bullet. A really lame bullet.",
                "dodge a bullet",
                Reading::Wordplay,
            ),
        ] {
            let d = resolve(text, key).unwrap();
            assert_eq!(d.sense, want, "{text} {d:?}");
        }
        assert!(
            resolve("Not by a long shot.", "long shot")
                .unwrap()
                .hint
                .contains("далеко не")
        );
        assert!(
            resolve("He lost face.", "save face")
                .unwrap()
                .hint
                .contains("Потерять")
        );
        assert!(WITNESSES.keys().all(|key| contextual(key)));
    }

    #[test]
    fn a_reactivated_image_needs_two_signals() {
        let play = resolve(
            "The sailor got cold feet before the wedding. His feet were freezing in the snow.",
            "cold feet",
        )
        .unwrap();
        assert!(play.image_echo && play.sense == Reading::Wordplay);
        let plain = resolve(
            "She got cold feet before the wedding. Her feet were fine.",
            "cold feet",
        )
        .unwrap();
        assert_eq!(plain.sense, Reading::Figurative);
        assert!(resolve("She got cold feet before the wedding.", "green light").is_none());
        let separate = resolve(
            "He stood in the dark. They kept him in the dark.",
            "in the dark",
        )
        .unwrap();
        assert!(separate.conflict && !separate.play_marker && !separate.image_echo);
    }
}
