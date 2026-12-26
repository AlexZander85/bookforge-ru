//! Evidence from Russian originals and translations. Lack of support is not evidence of an error.
use flate2::read::GzDecoder;
use regex::Regex;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::LazyLock;

pub const CODE: &str = "RU-COLLOCATION";
const DATA: &[u8] = include_bytes!("../../data/ru-naturalness-v2.json.gz");

#[derive(Deserialize)]
struct Data {
    version: u8,
    pairs: HashMap<String, (u32, u32, f64)>,
    government: HashMap<String, (u32, u32)>,
    tags: HashMap<String, HashMap<String, u32>>,
}

#[derive(Default)]
struct Register {
    one: HashMap<String, u32>,
    two: HashMap<String, u32>,
    previous: HashMap<String, u32>,
    context: HashMap<String, u32>,
    total: u32,
}

impl Register {
    fn new(counts: &HashMap<String, u32>) -> Self {
        let mut r = Self::default();
        for (tri, n) in counts {
            let (ab, c) = tri.rsplit_once(' ').expect("tag trigram");
            let (_, bc) = tri.split_once(' ').expect("tag trigram");
            let (b, _) = bc.split_once(' ').expect("tag bigram");
            for (counter, key) in [
                (&mut r.one, c),
                (&mut r.two, bc),
                (&mut r.previous, b),
                (&mut r.context, ab),
            ] {
                *counter.entry(key.into()).or_default() += n;
            }
            r.total += n;
        }
        r
    }
}

struct Model {
    data: Data,
    registers: HashMap<String, Register>,
}

static MODEL: LazyLock<Model> = LazyLock::new(|| {
    let data: Data = serde_json::from_reader(std::io::BufReader::new(GzDecoder::new(DATA)))
        .expect("validated Russian reference model");
    assert_eq!(data.version, 2);
    let registers = data
        .tags
        .iter()
        .map(|(key, grams)| (key.clone(), Register::new(grams)))
        .collect();
    Model { data, registers }
});

/// Counts are per distinct paragraph and per book. The last component is discounted log lift.
pub fn evidence(key: &str) -> Option<(u32, u32, f64)> {
    MODEL.data.pairs.get(key).copied()
}

/// Counts of observed case analyses, not a normative government dictionary.
pub fn government(key: &str) -> Option<(u32, u32)> {
    MODEL.data.government.get(key).copied()
}

fn count(table: &HashMap<String, u32>, key: &str) -> f64 {
    f64::from(table.get(key).copied().unwrap_or_default())
}

/// Mean conditional surprisal in bits, including the end-of-sentence event.
pub fn surprisal(tags: &[String], register: &str) -> Option<f64> {
    if tags.is_empty() {
        return None;
    }
    let r = MODEL.registers.get(register)?;
    let tri = &MODEL.data.tags[register];
    let (mut a, mut b) = ("^", "^");
    let mut bits = 0.;
    for c in tags.iter().map(String::as_str).chain(std::iter::once("$")) {
        let prior = (count(&r.one, c) + 1.) / (f64::from(r.total) + r.one.len() as f64 + 1.);
        let p2 = (count(&r.two, &format!("{b} {c}")) + 8. * prior) / (count(&r.previous, b) + 8.);
        let p3 = (count(tri, &format!("{a} {b} {c}")) + 16. * p2)
            / (count(&r.context, &format!("{a} {b}")) + 16.);
        bits -= p3.log2();
        a = b;
        b = c;
    }
    Some(bits / (tags.len() + 1) as f64)
}

pub(crate) struct Cue {
    source: Regex,
    key: &'static str,
    pub(crate) phrase: &'static str,
    #[cfg(feature = "syntax")]
    pub(crate) literal: &'static str,
}

static LEGACY_CUES: LazyLock<Vec<Cue>> = LazyLock::new(|| {
    [
        (
            r"mak(?:e|es|ing)|made",
            "a decision",
            "принять решение",
            "принять решение",
            "сделать делать взять брать",
        ),
        (
            r"pay|pays|paid|paying",
            "attention",
            "обратить внимание",
            "обратить внимание",
            "платить заплатить оплатить",
        ),
        (
            r"tak(?:e|es|ing)|took|taken",
            "measures",
            "принять мера",
            "принять меры",
            "взять брать",
        ),
        (
            r"mak(?:e|es|ing)|made",
            "an impression",
            "произвести впечатление",
            "произвести впечатление",
            "сделать делать изготовить",
        ),
        (
            r"mak(?:e|es|ing)|made",
            "an effort",
            "приложить усилие",
            "приложить усилия",
            "сделать делать поставить",
        ),
        (
            r"ask|asks|asked|asking",
            "a question",
            "задать вопрос",
            "задать вопрос",
            "спросить спрашивать",
        ),
        (
            r"mak(?:e|es|ing)|made",
            "a choice",
            "сделать выбор",
            "сделать выбор",
            "изготовить",
        ),
        (
            r"tak(?:e|es|ing)|took|taken",
            "part in",
            "принять участие",
            "принять участие в",
            "взять брать",
        ),
        (
            r"tak(?:e|es|ing)|took|taken",
            "a step",
            "сделать шаг",
            "сделать шаг",
            "взять брать",
        ),
        (
            r"draw|draws|drew|drawing|drawn",
            "a conclusion",
            "сделать вывод",
            "сделать вывод",
            "рисовать нарисовать",
        ),
        (
            r"play|plays|played|playing",
            "a role",
            "сыграть роль",
            "сыграть роль",
            "сделать делать",
        ),
        (
            r"bear|bears|bore|bearing",
            "responsibility",
            "нести ответственность",
            "нести ответственность",
            "носить",
        ),
        (
            r"conduct|conducts|conducted|conducting",
            "research",
            "провести исследование",
            "провести исследование",
            "исполнить исполнять",
        ),
        (
            r"cast|casts|casting",
            "a glance",
            "бросить взгляд",
            "бросить взгляд",
            "отливать отлить",
        ),
        (
            r"hold|holds|holding|held",
            "(?:his|her|my|their|our|your) breath",
            "затаить дыхание",
            "затаить дыхание",
            "держать",
        ),
    ]
    .into_iter()
    .map(|(verb, object, key, phrase, _literal)| Cue {
        source: Regex::new(&format!(
            r"(?i)\b(?:{verb})\s+{}\b",
            object.replace(' ', r"\s+")
        ))
        .expect("reviewed construction"),
        key,
        phrase,
        #[cfg(feature = "syntax")]
        literal: _literal,
    })
    .collect()
});

static EXTRA_CUES: LazyLock<Vec<Cue>> = LazyLock::new(|| {
    [
        (r"sh(?:ake|akes|aking|ook|aken)\s+hands", "пожать рука", "пожать руки", "трясти тряхнуть"),
        (r"(?:lose|loses|losing|lost)\s+consciousness", "потерять сознание", "потерять сознание", "проиграть проигрывать"),
        (r"(?:stop|stops|stopped|stopping)\s+to\s+catch\s+(?:my|your|his|her|their|our)\s+breath", "перевести дух", "остановиться, чтобы перевести дух", ""),
        (r"(?:hold|holds|holding|held)\s+back\s+a\s+smile", "сдержать улыбка", "сдержать улыбку", ""),
        (r"(?:dial|dials|dialed|dialled|dialing|dialling)\s+(?:a|the)\s+number", "набрать номер", "набрать номер", ""),
        (r"(?:pick|picks|picked|picking)\s+up\s+the\s+receiver", "снять трубка", "снять трубку", ""),
        (r"(?:clench|clenched|clenches|clenching)\s+(?:my|your|his|her|their|our)\s+fists?", "сжать кулак", "сжать кулак", ""),
        (r"(?:grit|grits|gritted|gritting)\s+(?:my|your|his|her|their|our)\s+teeth", "стиснуть зуб", "стиснуть зубы", ""),
        (r"(?:win|wins|winning|won)\s+a\s+victory", "одержать победа", "одержать победу", "сделать делать"),
        (r"(?:summon(?:s|ed|ing)?|muster(?:s|ed|ing)?)\s+(?:up\s+)?(?:the\s+)?courage", "набраться смелость", "набраться смелости", ""),
        (r"(?:draw|draws|drew|drawing|drawn|attract(?:s|ed|ing)?)\s+attention", "привлечь внимание", "привлечь внимание", "нарисовать рисовать"),
        (r"(?:take|takes|taking|took|taken)\s+a\s+deep\s+breath", "сделать вдох", "сделать глубокий вдох", "взять брать"),
        (r"lower(?:s|ed|ing)?\s+(?:my|your|his|her|their|our)\s+voice", "понизить голос", "понизить голос", ""),
        (r"(?:brew(?:s|ed|ing)?|mak(?:e|es|ing)|made)\s+(?:some\s+)?tea", "заварить чай", "заварить чай", "изготовить"),
        (r"(?:avert|averts|averted|averting)\s+(?:my|your|his|her|their|our)\s+gaze", "отвести взгляд", "отвести взгляд", ""),
    ].into_iter().map(|(pattern,key,phrase,_literal)| Cue {
        source: Regex::new(&format!(r"(?i)\b(?:{pattern})\b")).expect("reviewed construction"),
        key, phrase,
        #[cfg(feature="syntax")]
        literal:_literal,
    }).collect()
});

/// All fifteen v1 cues cleared its evidence threshold. Keep old jobs reproducible.
pub fn legacy_draft_phrase(text: &str) -> Option<&'static str> {
    LEGACY_CUES
        .iter()
        .find(|c| c.source.is_match(text))
        .map(|c| c.phrase)
}

pub(crate) fn cues(text: &str) -> impl Iterator<Item = &'static Cue> + '_ {
    LEGACY_CUES
        .iter()
        .chain(EXTRA_CUES.iter())
        .filter(move |cue| {
            cue.source.is_match(text)
                && evidence(&format!("verb {}", cue.key))
                    .is_some_and(|(n, books, _)| n >= 4 && books >= 3)
        })
}

pub fn draft_phrase(text: &str) -> Option<&'static str> {
    cues(text).next().map(|c| c.phrase)
}

#[cfg(feature = "syntax")]
#[path = "naturalness_syntax.rs"]
mod syntax;
#[cfg(feature = "syntax")]
pub use syntax::assess;
#[cfg(feature = "syntax")]
pub(crate) use syntax::review;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coverage_and_abstention() {
        assert_eq!(government("зависеть от Gen"), Some((363, 52)));
        assert!(government("вытащить под Gen").is_none());
        assert!(government("зависеть от Acc").is_none());
        assert!(government("расплыться в Dat").is_none());
        assert_eq!(
            evidence("verb принять решение").map(|v| (v.0, v.1)),
            Some((182, 43))
        );
        assert_eq!(evidence("verb неизвестное неизвестное"), None);
        assert!(surprisal(&[], "prose").is_none());
        let seq = vec![String::from("NOUN.Acc")];
        assert!(surprisal(&seq, "unknown").is_none());
        for group in ["prose", "dialogue", "nonfiction"] {
            assert!(surprisal(&seq, group).is_some_and(|v| v.is_finite() && v > 0.));
        }
    }
    #[test]
    fn cues_require_complete_expressions() {
        assert_eq!(draft_phrase("They shook hands."), Some("пожать руки"));
        assert_eq!(
            draft_phrase("I took a deep breath."),
            Some("сделать глубокий вдох")
        );
        assert_eq!(legacy_draft_phrase("They shook hands."), None);
        assert_eq!(
            legacy_draft_phrase("She paid attention."),
            Some("обратить внимание")
        );
        assert_eq!(draft_phrase("They shook. Hands up!"), None);
        assert_eq!(draft_phrase("We made a decision."), Some("принять решение"));
        assert_eq!(
            draft_phrase("She paid attention."),
            Some("обратить внимание")
        );
        assert_eq!(draft_phrase("He held his breath."), Some("затаить дыхание"));
        assert!(draft_phrase("I paid. Attention!").is_none());
        assert!(draft_phrase("He remade a decision.").is_none());
        assert!(draft_phrase("Pay attentionless people.").is_none());
    }
}
