use super::TrainingToken as Token;
use serde::Serialize;
use std::{collections::HashMap, sync::LazyLock};

struct Anchor {
    class: &'static str,
    ru: &'static str,
}

static INDEX: LazyLock<HashMap<&'static str, Anchor>> = LazyLock::new(|| {
    let mut index = HashMap::new();
    for line in include_str!("../../data/tree-anchors.txt").lines() {
        let (left, ru) = line
            .split_once(" : ")
            .expect("validated bilingual tree anchors");
        let mut words = left.split_whitespace();
        let class = words.next().unwrap();
        for key in words {
            assert!(index.insert(key, Anchor { class, ru }).is_none());
        }
    }
    index
});

fn parent(s: &[Token], i: usize) -> Option<usize> {
    let j = s.get(i)?.head.checked_sub(1)?;
    (j < s.len() && j != i).then_some(j)
}

fn children(s: &[Token], i: usize) -> impl Iterator<Item = &Token> {
    s.iter().filter(move |t| t.head == i + 1)
}

fn personal(t: &Token) -> bool {
    t.rel == "nmod:poss" && determiner(&t.form)
}

fn owner(s: &[Token], i: usize) -> Option<&str> {
    children(s, i)
        .find(|t| personal(t))
        .map(|t| t.form.as_str())
}

fn same_subject(subject: &str, det: &str) -> bool {
    matches!(
        (subject, det),
        ("i", "my")
            | ("he", "his")
            | ("she", "her")
            | ("we", "our")
            | ("they", "their")
            | ("you", "your")
            | ("it", "its")
    )
}

#[derive(Clone, Serialize)]
pub struct Pattern {
    pub noun: String,
    pub class: &'static str,
    pub owner: String,
    pub subject: String,
    pub relation: String,
    pub governor: String,
    pub shared: bool,
    pub features: Vec<String>,
}

fn pattern(s: &[Token], i: usize) -> Option<Pattern> {
    if !(3..=50).contains(&s.len()) {
        return None;
    }
    let t = &s[i];
    let anchor = INDEX.get(t.lemma.as_str())?;
    let verb = parent(s, i)?;
    let v = &s[verb];
    if v.pos != "VERB" || !matches!(t.pos.as_str(), "NOUN" | "ADV") {
        return None;
    }
    let det = owner(s, i).unwrap_or("");
    if anchor.class == "time" {
        if verb >= i || !matches!(t.rel.as_str(), "obl" | "obl:unmarked" | "advmod") {
            return None;
        }
    } else if det.is_empty() {
        return None;
    }
    let subs = children(s, verb)
        .filter(|x| x.rel == "nsubj")
        .collect::<Vec<_>>();
    let subject = match subs.as_slice() {
        [sub] if sub.pos == "PRON" => sub.form.as_str(),
        [sub] => sub.pos.as_str(),
        _ => "",
    };
    let shared = same_subject(subject, det);
    let prep = children(s, i)
        .find(|x| x.rel == "case")
        .map_or("", |x| x.form.as_str());
    let mut features = vec![
        format!("noun={}", t.lemma),
        format!("class={}", anchor.class),
        format!("det={det}"),
        format!(
            "prev={}",
            i.checked_sub(1).map_or("", |p| s[p].lemma.as_str())
        ),
        format!("first={}", s[0].form),
        format!("len={}", s.len() / 8),
        format!("dep:verb={}", v.lemma),
        format!("dep:edge={}", t.rel),
        format!("dep:subject={subject}"),
        format!("dep:shared={shared}"),
        format!("dep:prep={prep}"),
        format!("dep:outer={}", v.rel),
        format!("dep:direction={}", i < verb),
        format!("dep:distance={}", i.abs_diff(verb).min(6)),
        format!("dep:class_role={}:{}", anchor.class, t.rel),
        format!("dep:class_shared={}:{shared}", anchor.class),
        format!("dep:role_shared={}:{shared}", t.rel),
        format!("dep:pair={}:{}", v.lemma, t.lemma),
    ];
    for child in children(s, i) {
        features.push(format!("dep:child={}", child.rel));
    }
    features.sort();
    features.dedup();
    Some(Pattern {
        noun: t.lemma.clone(),
        class: anchor.class,
        owner: det.into(),
        subject: subject.into(),
        relation: t.rel.clone(),
        governor: v.lemma.clone(),
        shared,
        features,
    })
}

#[derive(Serialize)]
pub struct Pair {
    pub simple: bool,
    pub sentence: usize,
    pub target_sentence: usize,
    pub source: Pattern,
    pub target: String,
    pub target_relation: String,
    pub task: &'static str,
    pub y: bool,
}

fn ru_owner(t: &Token) -> bool {
    let a = t.lemma.replace('ё', "е");
    matches!(
        a.as_str(),
        "свой" | "мой" | "твой" | "наш" | "ваш" | "его" | "ее" | "их"
    ) || matches!(t.form.as_str(), "его" | "ее" | "её" | "их")
}

fn target(s: &[Token], i: usize) -> Option<(&'static str, bool)> {
    let head = parent(s, i)?;
    (s[head].pos == "VERB").then_some(("time_front", i < head))
}

fn pair(en: &[Vec<Token>], ru: &[Vec<Token>], sentence: usize, i: usize) -> Vec<Pair> {
    let Some(p) = pattern(&en[sentence], i) else {
        return vec![];
    };
    let keys = INDEX[p.noun.as_str()].ru;
    // A shared translation such as рука cannot disambiguate hand and arm in one paragraph.
    if en
        .iter()
        .flatten()
        .filter_map(|t| INDEX.get(t.lemma.as_str()))
        .filter(|a| {
            a.ru.split_whitespace()
                .any(|w| keys.split_whitespace().any(|k| k == w))
        })
        .count()
        != 1
    {
        return vec![];
    }
    let mut found = ru
        .iter()
        .enumerate()
        .flat_map(|(k, s)| s.iter().enumerate().map(move |(j, t)| (k, j, t)))
        .filter(|(_, _, t)| {
            let lemma = t.lemma.replace('ё', "е");
            matches!(t.pos.as_str(), "NOUN" | "ADV")
                && keys.split_whitespace().any(|key| key == lemma)
        });
    let Some((k, j, t)) = found.next() else {
        return vec![];
    };
    if found.next().is_some()
        || (en.len() == ru.len() && k != sentence)
        || parent(&ru[k], j).is_none() && t.head != 0
    {
        return vec![];
    }
    let make = |task, y| Pair {
        simple: simple(&en[sentence], i, &p)
            && en
                .iter()
                .flatten()
                .filter(|x| determiner(&x.form))
                .take(2)
                .count()
                == 1,
        sentence,
        target_sentence: k,
        source: p.clone(),
        target: t.lemma.clone(),
        target_relation: t.rel.clone(),
        task,
        y,
    };
    if p.class == "time" {
        return target(&ru[k], j)
            .map(|(task, y)| make(task, y))
            .into_iter()
            .collect();
    }
    let linked = children(&ru[k], j).any(ru_owner);
    let mut out = vec![make("implicit", !linked)];
    if p.relation == "obj"
        && matches!(t.rel.as_str(), "obj" | "obl")
        && parent(&ru[k], j).is_some_and(|v| ru[k][v].pos == "VERB")
    {
        out.push(make("object_to_oblique", t.rel == "obl"));
    }
    out
}

pub fn pairs(en: &[Vec<Token>], ru: &[Vec<Token>]) -> Vec<Pair> {
    if en.is_empty() || ru.is_empty() {
        return vec![];
    }
    en.iter()
        .enumerate()
        .flat_map(|(sentence, s)| (0..s.len()).flat_map(move |i| pair(en, ru, sentence, i)))
        .collect()
}

use bookforge_core::style::PossessorAdvice;

#[derive(serde::Deserialize)]
struct Model {
    schema: u8,
    threshold: f64,
    intercept: f64,
    weights: HashMap<String, f64>,
}

static MODEL: LazyLock<Model> = LazyLock::new(|| {
    let m: Model = serde_json::from_str(include_str!("../../data/tree-v1.json"))
        .expect("validated tree transfer model");
    assert_eq!(m.schema, 1);
    assert!((0.5..1.).contains(&m.threshold));
    m
});

impl Pattern {
    fn score(&self) -> f64 {
        let z = self.features.iter().fold(MODEL.intercept, |z, k| {
            z + MODEL.weights.get(k).copied().unwrap_or_default()
        });
        1. / (1. + (-z).exp())
    }
}

fn determiner(word: &str) -> bool {
    matches!(
        word,
        "my" | "his" | "her" | "our" | "your" | "their" | "its"
    )
}

fn simple(s: &[Token], i: usize, p: &Pattern) -> bool {
    if p.class != "body"
        || p.relation != "obj"
        || p.owner == "its"
        || i < 3
        || s.len() > 24
        || !matches!(
            p.subject.as_str(),
            "he" | "she" | "i" | "we" | "you" | "they"
        )
    {
        return false;
    }
    let Some(verb) = parent(s, i) else {
        return false;
    };
    verb + 2 == i
        && s[verb].rel == "root"
        && personal(&s[i - 1])
        && parent(s, i - 1) == Some(i)
        && s[verb - 1].rel == "nsubj"
        && parent(s, verb - 1) == Some(verb)
        && !s.iter().any(|t| {
            matches!(
                t.form.as_str(),
                "own"
                    | "but"
                    | "another"
                    | "other"
                    | "only"
                    | "instead"
                    | "not"
                    | "rather"
                    | "whose"
                    | "than"
            ) || matches!(
                t.rel.as_str(),
                "advcl" | "ccomp" | "xcomp" | "acl:relcl" | "conj"
            )
        })
}

#[derive(Serialize, Debug, Clone)]
pub struct Decision {
    pub block: usize,
    pub noun: String,
    pub governor: String,
    pub owner: String,
    pub subject: String,
    pub implicit_score: f64,
    pub advice: PossessorAdvice,
}

fn decide(block: usize, s: &[Token]) -> Option<Decision> {
    let i = s.iter().position(personal)?.checked_add(1)?;
    if i >= s.len() {
        return None;
    }
    let p = pattern(s, i)?;
    if !simple(s, i, &p) {
        return None;
    }
    let implicit_score = p.score();
    let advice = if !p.shared {
        PossessorAdvice::Distinct
    } else if implicit_score >= MODEL.threshold {
        PossessorAdvice::Implicit
    } else {
        return None;
    };
    Some(Decision {
        block,
        noun: p.noun,
        governor: p.governor,
        owner: p.owner,
        subject: p.subject,
        implicit_score,
        advice,
    })
}

#[derive(Default)]
pub(crate) struct Pending {
    sentences: Vec<(usize, String)>,
}
impl Pending {
    pub(crate) fn candidate(det: &str, noun: &str) -> bool {
        determiner(det) && INDEX.get(noun).is_some_and(|v| v.class == "body")
    }

    pub(crate) fn queue(&mut self, block: usize, paragraph: &str, sentence: &str) {
        if paragraph.len() <= 4096
            && super::WORD_RE
                .find_iter(paragraph)
                .filter(|w| determiner(&w.as_str().to_ascii_lowercase()))
                .take(2)
                .count()
                == 1
        {
            self.sentences.push((block, sentence.to_owned()));
        }
    }

    pub(crate) fn finish(
        self,
        m: &crate::MorphEngine,
        parser: Option<&ensyntax::Parser>,
    ) -> Vec<Decision> {
        let Some(parser) = parser else { return vec![] };
        self.sentences
            .into_iter()
            .filter_map(|(block, text)| {
                let tokens = super::tokenize_sentence(m, &text, true);
                if !(4..=24).contains(&tokens.len()) {
                    return None;
                }
                let arcs = super::parse_en(parser, &tokens)
                    .iter()
                    .map(|r| (r.head, r.deprel.to_owned()))
                    .collect();
                decide(block, &super::with_arcs(tokens, arcs))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tokens(lines: &[(&str, &str, usize, &str)]) -> Vec<Token> {
        lines
            .iter()
            .map(|(word, pos, head, rel)| Token {
                form: word.to_string(),
                lemma: word.to_string(),
                head: *head,
                rel: rel.to_string(),
                pos: pos.to_string(),
                feats: String::new(),
            })
            .collect()
    }
    #[test]
    fn binds_only_the_possessor_of_the_matching_noun() {
        let en = vec![tokens(&[
            ("he", "PRON", 2, "nsubj"),
            ("shake", "VERB", 0, "root"),
            ("his", "PRON", 4, "nmod:poss"),
            ("head", "NOUN", 2, "obj"),
        ])];
        let mut ru = vec![tokens(&[
            ("покачать", "VERB", 0, "root"),
            ("голова", "NOUN", 1, "obl"),
            ("его", "PRON", 4, "det"),
            ("друг", "NOUN", 1, "nsubj"),
        ])];
        let a = pairs(&en, &ru);
        assert_eq!(a.len(), 2);
        assert!(a[0].source.shared && a[0].y && a[1].y);
        ru[0][2].head = 2;
        assert!(!pairs(&en, &ru)[0].y);
        ru.push(tokens(&[("голова", "NOUN", 0, "root")]));
        assert!(pairs(&en, &ru).is_empty());
    }
    #[test]
    fn ownership_has_priority_over_probability() {
        let mut s = tokens(&[
            ("he", "PRON", 2, "nsubj"),
            ("raise", "VERB", 0, "root"),
            ("his", "PRON", 4, "nmod:poss"),
            ("hand", "NOUN", 2, "obj"),
        ]);
        let d = decide(0, &s).unwrap();
        assert_eq!(d.advice, PossessorAdvice::Implicit);
        assert!(d.implicit_score >= 0.90);
        s[2].form = "her".into();
        assert_eq!(decide(1, &s).unwrap().advice, PossessorAdvice::Distinct);
        s.push(tokens(&[("instead", "ADV", 2, "advmod")]).remove(0));
        assert!(decide(2, &s).is_none());
    }

    #[test]
    fn temporal_relation_requires_valid_head_and_sentence() {
        let mut en = vec![tokens(&[
            ("he", "PRON", 2, "nsubj"),
            ("arrive", "VERB", 0, "root"),
            ("yesterday", "ADV", 2, "advmod"),
        ])];
        let ru = vec![tokens(&[
            ("вчера", "ADV", 2, "advmod"),
            ("приехать", "VERB", 0, "root"),
        ])];
        assert!(pairs(&en, &ru)[0].y);
        for bad in [0, 3, 4, usize::MAX] {
            en[0][2].head = bad;
            assert!(pairs(&en, &ru).is_empty());
        }
    }
}
