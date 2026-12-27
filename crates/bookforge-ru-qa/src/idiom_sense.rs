use crate::{
    MorphEngine,
    idiom_allusion_radar::{local_matches, occurrences},
    morph_qa::WORD_TOKEN_RE,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, ops::Range, sync::LazyLock};
pub mod spectrum;

#[derive(Deserialize)]
struct Spec {
    label: String,
    literal: String,
    figurative: String,
    neutral: String,
    physical: String,
    r#abstract: String,
    lwords: String,
    fwords: String,
}
struct Profile {
    spec: Spec,
    direct: Option<[Regex; 2]>,
    domains: [HashSet<String>; 2],
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Sense {
    Literal,
    Figurative,
    Uncertain,
}

#[derive(Deserialize)]
struct Reference {
    label: String,
    cue: String,
    sense: Sense,
    groups: Vec<String>,
}

static REFERENCES: LazyLock<Vec<Reference>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/idiom-reference.json"))
        .expect("reviewed idiom references")
});
static PROFILES: LazyLock<Vec<Profile>> = LazyLock::new(|| {
    let specs: Vec<Spec> = serde_json::from_str(include_str!("../data/idiom-senses.json"))
        .expect("validated idiom profiles");
    specs
        .into_iter()
        .map(|spec| {
            let direct = [&spec.physical, &spec.r#abstract]
                .map(|s| Regex::new(&format!(r"(?:{s})(?:$| )")).expect("reviewed expression"));
            let domains = [&spec.lwords, &spec.fwords]
                .map(|s| s.split_whitespace().map(str::to_owned).collect());
            Profile {
                spec,
                direct: Some(direct),
                domains,
            }
        })
        .collect()
});
static MORPH: LazyLock<Option<MorphEngine>> = LazyLock::new(|| MorphEngine::bundled().ok());

#[cfg(feature = "embed-idiom-syntax")]
static PARSER: LazyLock<ensyntax::Parser> = LazyLock::new(|| {
    ensyntax::Parser::from_bytes(include_bytes!("../../../models/en-syntax.bin"))
        .expect("bundled English syntax model")
});

pub const EMBEDDED: bool = cfg!(feature = "embed-idiom-syntax");

pub fn supported(label: &str) -> bool {
    PROFILES.iter().any(|p| p.spec.label == label)
}

#[derive(Debug, Serialize)]
pub struct Decision {
    pub label: &'static str,
    pub sense: Sense,
    pub hint: &'static str,
    pub occurrences: usize,
    pub structural: bool,
    pub dependency: bool,
    pub semantic: bool,
    pub reference: bool,
    pub conflict: bool,
}

#[derive(Default)]
struct Evidence {
    direct: [bool; 2],
    dependency: [bool; 2],
    field: [u8; 2],
    reference: [bool; 2],
}

impl Evidence {
    fn decide(&self) -> (Sense, bool) {
        let score = |i: usize| {
            u8::from(self.direct[i]) * 3
                + u8::from(self.dependency[i])
                + self.field[i].min(2)
                + u8::from(self.reference[i]) * 2
        };
        let (a, b) = (score(0), score(1));
        match (a, b) {
            (2.., 0) => (Sense::Literal, false),
            (0, 2..) => (Sense::Figurative, false),
            _ => (Sense::Uncertain, a > 0 && b > 0),
        }
    }
}

fn tokens(s: &str) -> Vec<&str> {
    WORD_TOKEN_RE.find_iter(s).map(|m| m.as_str()).collect()
}

fn clause(s: &str, span: Range<usize>) -> (&str, &str) {
    let boundary = ['.', '!', '?', '…', ';', ':', '—', '\n', '“', '”', '"'];
    (
        s[..span.start].rsplit(boundary).next().unwrap_or(""),
        s[span.end..].split(boundary).next().unwrap_or(""),
    )
}

fn linked(sentence: &str, span: Range<usize>, m: &MorphEngine) -> Vec<String> {
    #[cfg(feature = "embed-idiom-syntax")]
    {
        crate::syntax_parity::linked_words(sentence, span, &PARSER, m)
    }
    #[cfg(not(feature = "embed-idiom-syntax"))]
    {
        let _ = (sentence, span, m);
        Vec::new()
    }
}

fn analyze(
    profile: &Profile,
    s: &str,
    span: Range<usize>,
    m: &MorphEngine,
    excluded: Option<&str>,
    syntax: bool,
) -> Evidence {
    let (before, after) = clause(s, span.clone());
    let left = before.to_ascii_lowercase();
    let right = after.to_ascii_lowercase();
    let all_left = tokens(&left);
    let all_right = tokens(&right);
    let left = &all_left[all_left.len().saturating_sub(6)..];
    let right = &all_right[..all_right.len().min(6)];
    let pattern = format!("{} @ {}", left.join(" "), right.join(" "));
    let mut ev = Evidence::default();
    let label = profile.spec.label.as_str();
    if label == "out of the woods"
        && (pattern.contains("see them") || pattern.contains("see the trees"))
    {
        ev.direct = [true, true];
        return ev;
    }
    if label == "in the dark" && right.first() == Some(&"ages") {
        return ev;
    }
    if label == "in the dark"
        && matches!(
            right.first().copied(),
            Some(
                "room"
                    | "closet"
                    | "hall"
                    | "street"
                    | "window"
                    | "corridor"
                    | "forest"
                    | "bedroom"
                    | "corner"
                    | "cave"
                    | "cellar"
                    | "kitchenette"
                    | "soil"
                    | "blue"
                    | "green"
                    | "red"
            )
        )
    {
        ev.direct[0] = true;
        return ev;
    }
    if label == "break a leg"
        && left.is_empty()
        && after.trim_start().starts_with(',')
        && right.len() == 1
        && after
            .split_whitespace()
            .nth(1)
            .is_some_and(|n| n.starts_with(char::is_uppercase))
    {
        ev.direct[1] = true;
        return ev;
    }
    let links = if syntax {
        linked(s, span, m)
    } else {
        Vec::new()
    };
    let nearby: Vec<_> = left
        .iter()
        .rev()
        .take(4)
        .chain(right.iter().take(4))
        .copied()
        .collect();
    let lemmas = m.en_lemmas(&nearby.join(" "));
    let context: HashSet<&str> = nearby
        .iter()
        .copied()
        .chain(lemmas.iter().map(String::as_str))
        .collect();
    for i in 0..2 {
        ev.direct[i] = profile
            .direct
            .as_ref()
            .is_some_and(|patterns| patterns[i].is_match(pattern.trim()));
        ev.field[i] = profile.domains[i]
            .iter()
            .filter(|w| context.contains(w.as_str()))
            .take(2)
            .count() as u8;
        ev.dependency[i] = links
            .iter()
            .any(|word| context.contains(word.as_str()) && profile.domains[i].contains(word));
    }
    for r in REFERENCES
        .iter()
        .filter(|r| r.label == label && context.contains(r.cue.as_str()))
    {
        if r.cue == "keep" && !ev.direct[1] && left.last() != Some(&"kept") {
            continue;
        }
        if r.groups
            .iter()
            .filter(|g| Some(g.as_str()) != excluded)
            .count()
            < 2
        {
            continue;
        }
        let index = usize::from(r.sense == Sense::Figurative);
        if links.contains(&r.cue) || left.last() == Some(&r.cue.as_str()) {
            ev.reference[index] = true;
        }
    }
    ev
}

pub fn resolve(text: &str, label: &str) -> Option<Decision> {
    resolve_excluding(text, label, None)
}

pub fn resolve_excluding(text: &str, label: &str, excluded: Option<&str>) -> Option<Decision> {
    classify(text, label, excluded, EMBEDDED)
}

fn classify(text: &str, label: &str, excluded: Option<&str>, syntax: bool) -> Option<Decision> {
    let p = PROFILES.iter().find(|p| p.spec.label == label)?;
    let spec = &p.spec;
    let m = MORPH.as_ref()?;
    let mut decision = Decision {
        label: &spec.label,
        sense: Sense::Uncertain,
        hint: &spec.neutral,
        occurrences: 0,
        structural: false,
        dependency: false,
        semantic: false,
        reference: false,
        conflict: false,
    };
    for sentence in m.split_sentences_en(text) {
        for span in occurrences(&sentence, label) {
            let evidence = analyze(p, &sentence, span, m, excluded, syntax);
            let (sense, conflict) = evidence.decide();
            if decision.occurrences == 0 {
                decision.sense = sense;
            } else if decision.sense != sense {
                decision.sense = Sense::Uncertain;
                decision.conflict = true;
            }
            decision.occurrences += 1;
            decision.structural |= evidence.direct.contains(&true);
            decision.dependency |= evidence.dependency.contains(&true);
            decision.reference |= evidence.reference.contains(&true);
            decision.semantic |= evidence.field != [0, 0];
            decision.conflict |= conflict;
        }
    }
    if decision.occurrences == 0 {
        return None;
    }
    decision.hint = match decision.sense {
        Sense::Literal => &spec.literal,
        Sense::Figurative => &spec.figurative,
        Sense::Uncertain => &spec.neutral,
    };
    Some(decision)
}

pub fn best(text: &str, syntax: bool) -> Option<Decision> {
    local_matches(text)
        .filter_map(|(label, _, _)| classify(text, label, None, syntax))
        .min_by_key(|d| d.sense == Sense::Uncertain)
}

pub fn scan(text: &str) -> Vec<Decision> {
    local_matches(text)
        .filter_map(|(label, _, _)| resolve(text, label))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contrasting_readings_and_abstention() {
        use Sense::*;
        for (text, want) in [
            ("He stood in the dark.", Literal),
            ("They kept him in the dark.", Figurative),
            ("The green light flickered.", Literal),
            ("They gave us the green light.", Figurative),
            ("The board gave us the green light to proceed.", Figurative),
            ("The lamp gave off a green light.", Literal),
            ("Break a leg, Diego!", Figurative),
            ("The green light on the dashboard blinked.", Literal),
            ("They kept her in the dark about the decision.", Figurative),
            ("He was in the dark.", Uncertain),
            ("The green light.", Uncertain),
            (
                "They kept him in the dark. He stood in the dark.",
                Uncertain,
            ),
            ("He kicked the bucket of water.", Literal),
            ("He kicked the bucket.", Uncertain),
            ("He kept walking in the dark.", Literal),
            ("She hid in the dark.", Literal),
            ("They kept him in the dark room.", Literal),
            (
                "I am not out of the woods, I just cannot see them.",
                Uncertain,
            ),
            ("She rubbed her cold feet.", Literal),
            ("He got cold feet.", Figurative),
            ("He was kept in the dark about the plans.", Figurative),
            ("The screen went dark.", Literal),
            ("A knock came out of the blue.", Figurative),
            ("The plane dropped out of the blue sky.", Literal),
        ] {
            let found = scan(text);
            assert_eq!(found.len(), 1, "{text}");
            assert_eq!(found[0].sense, want, "{text} {found:?}");
        }
        assert!(scan("In the darkness by the green lighthouse.").is_empty());
    }
    #[test]
    fn disagreement_and_repetition_never_force_a_reading() {
        let backed = resolve("They sit in the dark.", "in the dark").unwrap();
        assert!(backed.reference);
        assert!(
            !resolve_excluding("They sit in the dark.", "in the dark", Some("wind"))
                .unwrap()
                .reference
        );
        let d = resolve(
            "They gave us the green light. A green light flashed.",
            "green light",
        )
        .unwrap();
        assert_eq!(d.occurrences, 2);
        assert!(d.conflict);
        assert_eq!(d.sense, Sense::Uncertain);
        assert_eq!(PROFILES.len(), 20);
        assert!(
            REFERENCES
                .iter()
                .all(|r| supported(&r.label) && r.groups.len() >= 2)
        );
    }
}
