use super::{CODE, Cue, evidence, government, surprisal};
use crate::{MqmDimension, RuQaFinding, Severity, syntax_parity::TrainingToken};
use serde::Serialize;

#[derive(Serialize)]
pub struct Assessment {
    pub evidence: f64,
    pub pairs: Vec<String>,
    pub supported: Vec<(String, u32, u32)>,
    pub order: Vec<f64>,
    pub government: Vec<(String, u32, u32)>,
}

fn tag(w: &TrainingToken) -> String {
    let case = w.feats.split('|').find_map(|s| s.strip_prefix("Case="));
    match (w.pos.as_str(), case) {
        ("ADJ" | "NOUN" | "DET" | "PRON", Some(c)) => format!("{}.{c}", w.pos),
        _ => w.pos.clone(),
    }
}

fn prep(sent: &[TrainingToken], i: usize) -> Option<&str> {
    sent.iter()
        .rev()
        .find(|t| t.head == i + 1 && t.pos == "ADP" && t.rel == "case")
        .map(|t| t.lemma.as_str())
}

fn key(sent: &[TrainingToken], i: usize) -> Option<String> {
    let w = &sent[i];
    let j = w.head.checked_sub(1)?;
    let parent = sent.get(j)?;
    if i == j
        || i.abs_diff(j) > 5
        || w.lemma.chars().count() < 3
        || parent.lemma.chars().count() < 3
    {
        return None;
    }
    let rel = w.rel.split(':').next()?;
    let (a, b) = (&parent.lemma, &w.lemma);
    let link = match (rel, w.pos.as_str(), parent.pos.as_str()) {
        ("obj" | "iobj" | "obl", "NOUN", "VERB") => match prep(sent, i) {
            Some(p) => format!("verb:{p} {a} {b}"),
            None => format!("verb {a} {b}"),
        },
        ("amod", "ADJ", "NOUN") => format!("adj {b} {a}"),
        ("advmod", "ADV", "VERB") => format!("adv {b} {a}"),
        ("nsubj", "NOUN", "VERB") => format!("subject {a} {b}"),
        _ => return None,
    };
    Some(link.replace('ё', "е"))
}

fn governed(sent: &[TrainingToken], w: &TrainingToken) -> Option<String> {
    if w.rel != "case" || w.pos != "ADP" {
        return None;
    }
    let noun = sent.get(w.head.checked_sub(1)?)?;
    let verb = sent.get(noun.head.checked_sub(1)?)?;
    if noun.pos != "NOUN" || verb.pos != "VERB" {
        return None;
    }
    let tagged = tag(noun);
    let (_, case) = tagged.split_once('.')?;
    Some(format!("{} {} {case}", verb.lemma, w.lemma).replace('ё', "е"))
}

pub fn assess(sentences: &[Vec<TrainingToken>], reg: &str) -> Assessment {
    let mut result = Assessment {
        evidence: 0.,
        pairs: vec![],
        supported: vec![],
        order: vec![],
        government: vec![],
    };
    for sent in sentences {
        let tags = sent.iter().map(tag).collect::<Vec<_>>();
        if let Some(bits) = surprisal(&tags, reg) {
            result.order.push(bits);
        }
        for (i, w) in sent.iter().enumerate() {
            if let Some(k) = governed(sent, w)
                && let Some((count, books)) = government(&k)
            {
                result.government.push((k, count, books));
            }
            let Some(k) = key(sent, i) else { continue };
            if let Some((count, books, lift)) = evidence(&k) {
                result.evidence += lift;
                result.supported.push((k.clone(), count, books));
            }
            result.pairs.push(k);
        }
    }
    result
}

pub(crate) fn review(cues: &[&Cue], sent: &[TrainingToken]) -> Option<RuQaFinding> {
    for (i, w) in sent.iter().enumerate() {
        let Some(k) = key(sent, i) else { continue };
        if !k.starts_with("verb ") || evidence(&k).is_some() {
            continue;
        }
        let verb = &sent[w.head - 1];
        let Some(cue) = cues.iter().find(|c| {
            c.key
                .split_once(' ')
                .is_some_and(|(_, noun)| noun == w.lemma)
                && c.literal.split_whitespace().any(|a| a == verb.lemma)
        }) else {
            continue;
        };
        let (count, books, _) = evidence(&format!("verb {}", cue.key))?;
        return Some(RuQaFinding {
            code: CODE.into(),
            dimension: MqmDimension::Fluency,
            severity: Severity::Hint,
            message: format!(
                "Проверьте сочетание по контексту. Вариант «{}» встречается в разных формах в {count} абзацах из {books} книг.",
                cue.phrase
            ),
            snippet: format!("{} … {}", verb.form, w.form),
        });
    }
    None
}
