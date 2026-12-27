use super::warning;
use crate::{
    MorphEngine, RuQaFinding, check_first_person_gender_slips_with_morph, normalize_gender,
};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy)]
pub struct Turn<'a> {
    pub section: &'a str,
    pub source: &'a str,
    pub target: &'a str,
    pub narrator: Option<&'a str>,
}

#[derive(Default, Debug)]
pub struct Attribution {
    pub speaker: Option<String>,
    pub inferred: bool,
    pub findings: Vec<RuQaFinding>,
}

static EN_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?i)[’”"]\s*(?:(?:said|asked|replied|whispered|shouted|answered|demanded|interrupted)\s+([\p{L}-]+)|([\p{L}-]+)\s+(?:said|asked|replied|whispered|shouted|answered|demanded|interrupted|broke in|pointed out)\b)"#
).unwrap()
});
static RU_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)^(?:(?:сказал|ответил|спросил|прошептал|крикнул|добавил|перебил|возразил|потребовал)[аи]?|вмешал(?:ась|ись|ся)|произн[её]с(?:ла|ли)?)\s+(?:ответа\s+)?([\p{L}-]+)\b"
).unwrap()
});
static IMPLICIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[.!?…]\s+)(?:я\s+)?помню,\s+как\s+([\p{L}]+)\b").unwrap()
});
static RECALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[.!?…]\s+)I\s+remember\s+[a-z]+ing\b").unwrap());

fn quoted(s: &str) -> bool {
    s.trim_start().starts_with(['—', '–', '«', '“', '‘', '"'])
}

/// A literal name can group turns without guessing gender or alternating speakers.
pub(super) fn named_voice(source: &str) -> Option<&str> {
    let mut matches = EN_TAG.captures_iter(source);
    let cap = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let name = cap.get(1).or_else(|| cap.get(2))?;
    let token = name.as_str();
    if !token.starts_with(char::is_uppercase)
        || matches!(
            token,
            "I" | "He"
                | "She"
                | "We"
                | "You"
                | "They"
                | "It"
                | "The"
                | "My"
                | "One"
                | "Someone"
                | "Nobody"
        )
    {
        return None;
    }
    if cap.get(1).is_some()
        && let Some(tail) = source[name.end()..].strip_prefix(' ')
        && tail.starts_with(char::is_uppercase)
    {
        let n = tail
            .find(|c: char| !c.is_alphabetic())
            .unwrap_or(tail.len());
        return Some(&source[name.start()..name.end() + 1 + n]);
    }
    Some(token)
}

fn single_name<'a>(token: &str, names: &'a [(String, String)]) -> Option<&'a str> {
    let mut candidates = names
        .iter()
        .filter(|(en, _)| en.eq_ignore_ascii_case(token))
        .map(|(_, ru)| ru.as_str());
    let first = candidates.next()?;
    (!first.trim().is_empty() && candidates.all(|n| n == first)).then_some(first)
}

pub(super) fn gender<'a>(name: &str, characters: &'a [(String, String)]) -> Option<&'a str> {
    let mut matches = characters
        .iter()
        .filter(|(n, _)| n.to_lowercase() == name.to_lowercase())
        .map(|(_, g)| g.as_str());
    let first = matches.next()?;
    matches
        .all(|g| normalize_gender(g) == normalize_gender(first))
        .then_some(first)
}

fn check_voice(out: &mut Attribution, text: &str, expected: &str, m: &MorphEngine) {
    if let Some(slip) = check_first_person_gender_slips_with_morph(text, expected, m).first() {
        out.findings.push(warning(
            "SPEAKER-GENDER",
            format!(
                "Проверьте род в реплике, говорящий — {}",
                out.speaker.as_deref().unwrap_or("рассказчик")
            ),
            &slip.verb,
        ));
    }
}

fn explicit(
    t: Turn<'_>,
    names: &[(String, String)],
    characters: &[(String, String)],
    m: &MorphEngine,
) -> Attribution {
    let mut out = Attribution::default();
    let target = t.target.trim();
    if !quoted(target) {
        if let (Some(g), Some(cap)) = (t.narrator, IMPLICIT.captures(target))
            && RECALL.is_match(t.source.trim())
        {
            check_voice(&mut out, &format!("Я {}", &cap[1]), g, m);
        }
        return out;
    }
    let body = target
        .trim_start_matches(['—', '–', '«', '“', '"'])
        .trim_start();
    let (line, remark) = body.split_once(" — ").unwrap_or((body, ""));
    let tag = RU_TAG.captures(remark);
    let ru = tag.as_ref().map(|c| &c[1]);
    let cap = EN_TAG.captures(t.source);
    let en = cap
        .as_ref()
        .and_then(|c| c.get(1).or_else(|| c.get(2)))
        .map(|x| x.as_str());
    if ru == Some("я") || en == Some("I") {
        out.speaker = Some("рассказчик".into());
        if let Some(g) = t.narrator {
            check_voice(&mut out, remark, g, m);
            check_voice(&mut out, line, g, m);
        }
        return out;
    }
    let from_source = en.and_then(|n| single_name(n, names));
    let from_target =
        ru.filter(|n| gender(n, characters).is_some() || names.iter().any(|(_, name)| name == n));
    if let (Some(a), Some(b)) = (from_source, from_target)
        && a.to_lowercase() != b.to_lowercase()
    {
        out.findings.push(warning(
            "SPEAKER-IDENTITY",
            format!("Проверьте говорящего: {a} / {b}"),
            remark,
        ));
        return out;
    }
    let Some(name) = from_source.or(from_target).or(ru) else {
        return out;
    };
    let expected = gender(name, characters).or(match name {
        "брат" | "отец" | "муж" | "он" => Some("m"),
        "сестра" | "мать" | "жена" | "она" => Some("f"),
        _ => None,
    });
    if from_source.is_some() || from_target.is_some() {
        out.speaker = Some(name.into());
    }
    if let Some(g) = expected {
        out.speaker = Some(name.into());
        check_voice(&mut out, line, g, m);
    }
    out
}

// Only infer inside a two-person run bracketed by agreeing attributions.
fn interpolate(run: &mut [Attribution]) {
    let anchors: Vec<_> = run
        .iter()
        .enumerate()
        .filter_map(|(i, a)| a.speaker.clone().map(|s| (i, s)))
        .collect();
    let mut people: Vec<_> = anchors.iter().map(|(_, s)| s).collect();
    people.sort();
    people.dedup();
    if people.len() != 2
        || people
            .iter()
            .any(|s| matches!(s.as_str(), "он" | "она" | "рассказчик"))
    {
        return;
    }
    for pair in anchors.windows(2) {
        let ((start, a), (end, b)) = (&pair[0], &pair[1]);
        if end - start > 6 || (a == b) != ((end - start) % 2 == 0) {
            continue;
        }
        let other = if people[0] == a { people[1] } else { people[0] };
        for (i, slot) in run[start + 1..*end].iter_mut().enumerate() {
            slot.speaker = Some(if i % 2 == 0 { other.clone() } else { a.clone() });
            slot.inferred = true;
        }
    }
}

pub fn attribute(
    turns: &[Turn<'_>],
    names: &[(String, String)],
    characters: &[(String, String)],
    m: &MorphEngine,
) -> Vec<Attribution> {
    let mut results: Vec<_> = turns
        .iter()
        .map(|t| explicit(*t, names, characters, m))
        .collect();
    let mut start = 0;
    for (i, t) in turns.iter().enumerate() {
        // A missing attribution inside an author remark can hide a third speaker.
        let unresolved_remark = results[i].speaker.is_none() && t.target.contains(" — ");
        let dialogue = quoted(t.target)
            && !unresolved_remark
            && results[i]
                .findings
                .iter()
                .all(|f| f.code != "SPEAKER-IDENTITY");
        if !dialogue || (i > 0 && t.section != turns[i - 1].section) {
            interpolate(&mut results[start..i]);
            super::speaker_hmm::resolve(&mut results[start..i], &turns[start..i], characters, m);
            start = i + usize::from(!dialogue);
        }
    }
    interpolate(&mut results[start..]);
    super::speaker_hmm::resolve(&mut results[start..], &turns[start..], characters, m);
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    fn turn(source: &'static str, target: &'static str) -> Turn<'static> {
        Turn {
            section: "a",
            source,
            target,
            narrator: Some("f"),
        }
    }
    #[test]
    fn recall_inside_narration_excludes_explicit_other_subjects() {
        let m = MorphEngine::bundled().unwrap();
        let turns = [
            turn(
                "We left. I remember waking up.",
                "Мы уехали. Помню, как проснулся.",
            ),
            turn(
                "I remember how my brother woke up.",
                "Помню, как проснулся брат.",
            ),
        ];
        let results = attribute(&turns, &[], &[], &m);
        assert_eq!(results[0].findings.len(), 1);
        assert!(results[1].findings.is_empty());
    }

    #[test]
    fn separates_voice_from_attribution() {
        let m = MorphEngine::bundled().unwrap();
        let turns = [
            turn("‘Wait,’ I said.", "— Постой, — сказал я."),
            turn("‘Wait,’ I said.", "— Постой, — сказала я."),
            turn(
                "‘I was ready,’ my brother said.",
                "— Я был готов, — сказал брат.",
            ),
            turn(
                "‘I was ready,’ my brother said.",
                "— Я была готова, — сказал брат.",
            ),
            turn("I remember waking up.", "Помню, как проснулся."),
            turn("I remember waking up.", "Помню, как проснулась."),
        ];
        let results = attribute(&turns, &[], &[], &m);
        assert_eq!(
            results
                .iter()
                .map(|r| !r.findings.is_empty())
                .collect::<Vec<_>>(),
            [true, false, false, true, true, false]
        );
    }
    #[test]
    fn interrupted_dialogue_respects_attribution_and_unknown_remarks() {
        let m = MorphEngine::bundled().unwrap();
        let names = vec![
            ("Mark".into(), "Марк".into()),
            ("Anne Marie".into(), "Анн-Мари".into()),
        ];
        let notes = attribute(
            &[
                turn("‘Yes,’ Mark said.", "— Да, — сказал Марк."),
                turn("‘No,’ Anne Marie broke in.", "— Нет, — перебила Анн-Мари."),
                turn(
                    "‘Now!’ A voice crackled.",
                    "— Сейчас! — Голос едва пробивался.",
                ),
                turn("‘How?’ I demanded.", "— Как? — потребовала я ответа."),
            ],
            &names,
            &[],
            &m,
        );
        assert_eq!(notes[1].speaker.as_deref(), Some("Анн-Мари"));
        assert!(!notes[1].inferred);
        assert!(notes[2].speaker.is_none());
        assert_eq!(notes[3].speaker.as_deref(), Some("рассказчик"));
    }

    #[test]
    fn hmm_uses_evidence_without_creating_gender_findings() {
        let m = MorphEngine::bundled().unwrap();
        let a = turn("‘Hi,’ said Anna.", "— Привет, — сказала Анна.");
        let b = turn("‘Hi,’ Mark said.", "— Привет, — сказал Марк.");
        let c = turn("‘Hi,’ said Ivan.", "— Привет, — сказал Иван.");
        let x = turn("‘Yes.’", "— Да.");
        let y = turn("‘I came.’", "— Я пришла.");
        let names = vec![
            ("Anna".into(), "Анна".into()),
            ("Mark".into(), "Марк".into()),
            ("Ivan".into(), "Иван".into()),
        ];
        let chars = vec![
            ("Анна".into(), "f".into()),
            ("Марк".into(), "m".into()),
            ("Иван".into(), "m".into()),
        ];
        let notes = attribute(&[a, b, y, c, x], &names, &chars, &m);
        assert_eq!(notes[2].speaker.as_deref(), Some("Анна"));
        assert!(notes[2].inferred && notes[2].findings.is_empty());
        assert!(notes[4].speaker.is_none());
        let unknown = attribute(&[a, b, x, b, c], &names, &chars, &m);
        assert!(unknown[2].speaker.is_none());
        let contradicted = attribute(&[a, y, a, b], &names, &chars, &m);
        assert!(contradicted[1].speaker.is_none());
    }

    #[test]
    fn only_bracketed_turns_and_never_across_sections() {
        let m = MorphEngine::bundled().unwrap();
        let a = turn("‘Hi,’ said Anna.", "— Привет, — сказала Анна.");
        let b = turn("‘Hi,’ Mark said.", "— Привет, — сказал Марк.");
        let x = turn("‘Yes.’", "— Да.");
        let names = vec![
            ("Anna".into(), "Анна".into()),
            ("Mark".into(), "Марк".into()),
        ];
        let turns = [a, x, x, b, x, Turn { section: "b", ..b }];
        let results = attribute(&turns, &names, &[], &m);
        assert_eq!(results[1].speaker.as_deref(), Some("Марк"));
        assert!(results[1].inferred);
        assert!(results[4].speaker.is_none());
        assert!(results[2].findings.is_empty());
    }
}
