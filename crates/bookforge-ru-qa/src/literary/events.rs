use super::warning;
use crate::{MorphEngine, RuQaFinding};
use bookforge_core::marker::strip_marker_tokens;
use regex::Regex;
use std::sync::LazyLock;

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?iu)\p{L}+(?:['’]\p{L}+)?").unwrap());
static EXPLICIT_NEG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:не|нет|нельзя|никто|ничто|никого|ничего|никогда|некому|нечего)\b",
    )
    .unwrap()
});
static QUANTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[\s(=])(?P<sign>[-−+]|минус\s+|minus\s+)?(?P<n>\d+(?:[.,]\d+)?)\b")
        .unwrap()
});

fn signed_values(text: &str) -> Vec<(String, bool)> {
    QUANTITY
        .captures_iter(text)
        .map(|c| {
            let negative = c.name("sign").is_some_and(|s| s.as_str() != "+");
            (c["n"].replace(',', "."), negative)
        })
        .collect()
}

fn lost_sign(en: &str, ru: &str) -> bool {
    if !en.contains(|c: char| c.is_ascii_digit()) {
        return false;
    }
    let a = signed_values(en);
    let b = signed_values(ru);
    a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| x.0 == y.0) && a != b
}

fn words(text: &str) -> Vec<String> {
    WORD.find_iter(text)
        .map(|w| w.as_str().to_lowercase().replace('’', "'"))
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub struct Event {
    pub predicate: &'static str,
    pub negated: bool,
    pub position: usize,
}

fn predicate(word: &str) -> Option<&'static str> {
    match word {
        "rescue" | "save" | "спасти" | "спасать" => Some("rescue"),
        "kill" | "убить" | "убивать" => Some("kill"),
        "help" | "помочь" | "помогать" => Some("help"),
        "sign" | "подписать" | "подписывать" => Some("sign"),
        "promise" | "обещать" | "пообещать" => Some("promise"),
        "stay" | "остаться" | "оставаться" => Some("stay"),
        "open" | "открыть" | "открывать" => Some("open"),
        "close" | "закрыть" | "закрывать" => Some("close"),
        "see" | "увидеть" | "видеть" => Some("see"),
        "hear" | "слышать" | "услышать" => Some("hear"),
        "tell" | "сказать" | "говорить" | "рассказать" => Some("tell"),
        "wait" | "ждать" | "подождать" => Some("wait"),
        "go" | "пойти" | "идти" | "уйти" => Some("go"),
        _ => None,
    }
}

fn action(word: &str, en: bool, m: &MorphEngine) -> Option<&'static str> {
    if en {
        let d = m.en_dict();
        return d
            .analyze(word)
            .iter()
            .find_map(|p| (d.ud_tag(p.ud)?.pos() == "VERB").then(|| predicate(&p.lemma))?);
    }
    let d = m.ru_dict();
    d.analyze(word).iter().find_map(|p| {
        let tag = d.ud_tag(p.ud)?;
        (tag.pos() == "VERB" && tag.feat("Voice") != Some("Pass")).then(|| predicate(&p.lemma))?
    })
}

fn extract(tokens: &[String], en: bool, m: &MorphEngine) -> Vec<Event> {
    tokens
        .iter()
        .enumerate()
        .filter_map(|(i, w)| {
            let predicate = action(w, en, m)?;
            let negated = tokens[i.saturating_sub(2)..i]
                .iter()
                .rev()
                .take_while(|t| {
                    !matches!(t.as_str(), "to" | "и" | "and" | "но" | "but")
                        && action(t, en, m).is_none()
                })
                .any(|t| {
                    matches!(
                        t.as_str(),
                        "не" | "not" | "never" | "nobody" | "nothing" | "neither" | "cannot"
                    ) || t.ends_with("n't")
                });
            Some(Event {
                predicate,
                negated,
                position: i,
            })
        })
        .collect()
}

fn case_matches(surface: &str, name: &str, case: &str, m: &MorphEngine) -> bool {
    let d = m.ru_dict();
    d.analyze(surface).iter().any(|a| {
        a.lemma.eq_ignore_ascii_case(name)
            && d.ud_tag(a.ud).and_then(|t| t.feat("Case")) == Some(case)
    })
}

fn reversed(en: &[String], ru: &[String], names: &[(String, String)], m: &MorphEngine) -> bool {
    if en.len() < 3 || ru.len() < 3 || en[0] == en[2] {
        return false;
    }
    let resolve = |token: &str| {
        let mut options = names.iter().filter(|(src, _)| src.to_lowercase() == token);
        let first = options.next()?.1.to_lowercase();
        options
            .all(|(_, target)| target.to_lowercase() == first)
            .then_some(first)
    };
    let (Some(a), Some(b)) = (resolve(&en[0]), resolve(&en[2])) else {
        return false;
    };
    if a == b {
        return false;
    }
    let roles = |subject: &str, object: &str| {
        case_matches(subject, &b, "Nom", m)
            && case_matches(object, &a, "Acc", m)
            && !case_matches(subject, &b, "Acc", m)
            && !case_matches(object, &a, "Nom", m)
    };
    roles(&ru[0], &ru[2]) || roles(&ru[2], &ru[0])
}

fn check_pair(
    src: &str,
    tgt: &str,
    names: &[(String, String)],
    m: &MorphEngine,
) -> Option<RuQaFinding> {
    let en = words(src);
    let ru = words(tgt);
    if lost_sign(src, tgt) {
        return Some(warning(
            "EVENT-SIGN",
            "Проверьте знак числового значения",
            src,
        ));
    }
    if en.is_empty() || ru.is_empty() || en.len() > 48 || ru.len() > 48 {
        return None;
    }
    if en.windows(2).any(|p| {
        p[0] == "not"
            && matches!(
                p[1].as_str(),
                "all" | "everyone" | "everybody" | "everything"
            )
    }) && ru
        .iter()
        .any(|w| matches!(w.as_str(), "никто" | "ничто" | "никого" | "ничего"))
        && !en
            .iter()
            .any(|w| matches!(w.as_str(), "nobody" | "nothing" | "none"))
    {
        return Some(warning(
            "EVENT-QUANTIFIER",
            "Проверьте частичное и полное отрицание",
            src,
        ));
    }
    let en_must = en.iter().any(|t| t == "must");
    let en_must_not = en.iter().any(|t| matches!(t.as_str(), "mustn't"))
        || en.windows(2)
            .any(|w| w[0] == "must" && w[1] == "not");
    let en_modal_hedge = en
        .iter()
        .any(|t| matches!(t.as_str(), "can" | "could" | "may" | "might" | "should" | "perhaps" | "probably"));
    let en_must_have_been = en.windows(3).any(|w| {
        w[0] == "must" && w[1] == "have" && w[2] == "been"
    });
    let ru_weak = ru.iter().any(|t| {
        matches!(
            t.as_str(),
            "стоит" | "следует" | "может" | "можно" | "вправе" | "желательно" | "лучше"
        )
    });
    let tgt_lower = tgt.to_lowercase();
    let ru_epistemic = ["должно быть", "наверняка", "похоже", "видимо", "вероятно"]
        .iter()
        .any(|marker| tgt_lower.contains(marker));
    if en_must
        && ru_weak
        && !en_modal_hedge
        && !en_must_not
        && !en_must_have_been
        && !ru_epistemic
    {
        return Some(warning(
            "EVENT-MODALITY",
            "Проверьте, не ослаблено ли требование до совета",
            src,
        ));
    }
    let left = extract(&en, true, m);
    let right = extract(&ru, false, m);
    let unique = |items: &[Event], key| items.iter().filter(|e| e.predicate == key).count() == 1;
    for event in &left {
        if !unique(&left, event.predicate) || !unique(&right, event.predicate) {
            continue;
        }
        let other = right.iter().find(|r| r.predicate == event.predicate)?;
        if event.negated != other.negated
            && (left.len() > 1 || !EXPLICIT_NEG.is_match(tgt) || other.negated)
            && !src.to_ascii_lowercase().contains("not only")
            && !tgt.to_lowercase().contains("не только")
        {
            return Some(warning(
                "EVENT-POLARITY",
                format!("Проверьте отрицание при действии {}", event.predicate),
                src,
            ));
        }
        if event.position == 1 && other.position == 1 && reversed(&en, &ru, names, m) {
            return Some(warning(
                "EVENT-ROLES",
                "Проверьте, кто совершил действие и над кем",
                src,
            ));
        }
    }
    None
}

pub fn compare(
    source: &str,
    target: &str,
    names: &[(String, String)],
    m: &MorphEngine,
) -> Vec<RuQaFinding> {
    let en = m.split_sentences_en(&strip_marker_tokens(source));
    let ru = m.split_sentences_ru(&strip_marker_tokens(target));
    if en.len() != ru.len() {
        return Vec::new();
    }
    en.iter()
        .zip(&ru)
        .filter_map(|(s, t)| check_pair(s, t, names, m))
        .take(4)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cannot_is_already_negative() {
        let m = MorphEngine::bundled().unwrap();
        let text = "I speak to it, but it cannot hear me.";
        assert!(compare(text, "Я говорю с ним, но он меня не слышит.", &[], &m).is_empty());
        assert_eq!(
            compare(text, "Я говорю с ним, и он меня слышит.", &[], &m).len(),
            1
        );
    }

    #[test]
    fn negative_subjects_quantifiers_and_signed_values() {
        let m = MorphEngine::bundled().unwrap();
        let assess = |en, ru| compare(en, ru, &[], &m);
        assert!(
            assess(
                "Apparently nobody had told her.",
                "Видимо, ей так никто и не сказал."
            )
            .is_empty()
        );
        assert!(assess("Not everyone came.", "Пришли не все.").is_empty());
        assert_eq!(
            assess("Not everyone came.", "Никто не пришёл.")[0].code,
            "EVENT-QUANTIFIER"
        );
        assert!(assess("It was -20.5.", "Было минус 20,5.").is_empty());
        assert_eq!(assess("It was -20.", "Было 20.")[0].code, "EVENT-SIGN");
        assert!(!lost_sign("A-10", "А-10"));
    }
    #[test]
    fn public_pair_audit_preserves_refrains_and_detects_loss() {
        let m = MorphEngine::bundled().unwrap();
        let source = "He waited. He waited. He waited. He waited.";
        let check = |ru| crate::audit_pair(source, ru, &[], &Default::default(), &m).findings;
        assert!(
            !check("Он ждал. Он ждал. Он ждал. Он ждал.")
                .iter()
                .any(|f| f.code == "RHYTHM-MONOTONOUS")
        );
        assert!(check("Он ждал.").iter().any(|f| f.code == "MOTIF-REFRAIN"));
    }
    #[test]
    fn roles_follow_cases_not_word_order() {
        let m = MorphEngine::bundled().unwrap();
        let names = vec![
            ("Mark".into(), "Марк".into()),
            ("Anna".into(), "Анна".into()),
        ];
        let assess = |ru| compare("Mark rescued Anna.", ru, &names, &m);
        assert!(assess("Марк спас Анну.").is_empty());
        assert!(assess("Анну спас Марк.").is_empty());
        assert_eq!(
            compare(
                "Mark rescued Anna from the fire.",
                "Анна спасла Марка из огня.",
                &names,
                &m
            )
            .len(),
            1
        );
        assert_eq!(
            assess("Анна спасла Марка.")
                .first()
                .map(|f| f.code.as_str()),
            Some("EVENT-ROLES")
        );
    }
    #[test]
    fn predicate_and_modal_change() {
        let m = MorphEngine::bundled().unwrap();
        for (en, good, bad) in [
            (
                "He did not sign the letter.",
                "Он не подписал письмо.",
                "Он подписал письмо.",
            ),
            (
                "She didn't promise to stay.",
                "Она не обещала остаться.",
                "Она обещала не оставаться.",
            ),
            ("You must leave.", "Вы должны уйти.", "Вам стоит уйти."),
            ("You must be quiet.", "Вы должны молчать.", "Вам можно молчать."),
            (
                "He didn’t open the door.",
                "Он не открыл дверь.",
                "Он открыл дверь.",
            ),
        ] {
            assert!(compare(en, good, &[], &m).is_empty(), "{good}");
            assert!(!compare(en, bad, &[], &m).is_empty(), "{bad}");
        }
        assert!(
            compare(
                "He did not open the door.",
                "Он замер. Дверь закрыта.",
                &[],
                &m
            )
            .is_empty()
        );
    }

    #[test]
    fn cal01_polarity_not_masked_by_soft_negatives_and_epistemic_must_guarded() {
        let m = MorphEngine::bundled().unwrap();
        // Single-event sentence with soft `без` must still flag the lost negation.
        let flagged = compare(
            "He did not sign the letter.",
            "Он подписал письмо без колебаний.",
            &[],
            &m,
        );
        assert!(
            flagged.iter().any(|f| f.code == "EVENT-POLARITY"),
            "{flagged:?}"
        );
        assert!(
            compare(
                "He did not sign the letter.",
                "Он не подписал письмо без колебаний.",
                &[],
                &m
            )
            .is_empty()
        );
        // `must be` must not be suppressed by the word `be`.
        assert!(
            compare("You must be quiet.", "Вам можно помолчать.", &[], &m)
                .iter()
                .any(|f| f.code == "EVENT-MODALITY")
        );
        assert!(
            compare("You must be quiet.", "Вы должны молчать.", &[], &m).is_empty()
        );
        // Permission/potential weakenings are caught.
        for weak in ["Вам вправе уехать.", "Вам желательно уехать."] {
            assert!(
                compare("You must leave.", weak, &[], &m)
                    .iter()
                    .any(|f| f.code == "EVENT-MODALITY"),
                "{weak}"
            );
        }
        // Epistemic `must have been` / `должно быть` stays quiet.
        assert!(
            compare(
                "He must have been tired.",
                "Он, должно быть, устал.",
                &[],
                &m
            )
            .is_empty()
        );
        assert!(
            compare("You must not leave.", "Вам нельзя уходить.", &[], &m).is_empty()
        );
    }
}
