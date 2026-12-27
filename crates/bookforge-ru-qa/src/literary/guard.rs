//! Independent checks on the actual candidate, after the editor has voted.
use super::{cohesion, events, motifs, parallel, speakers};
use crate::{MorphEngine, check_semantic_drift_with_morph, missing_numbers};
use bookforge_core::marker::strip_marker_tokens;

pub struct Guard<'a> {
    pub morph: &'a MorphEngine,
    pub terms: &'a [(String, String)],
    pub names: &'a [(String, String)],
}

fn new_loss(mut old: Vec<String>, new: Vec<String>) -> bool {
    for s in new {
        let Some(i) = old.iter().position(|v| v == &s) else {
            return true;
        };
        old.swap_remove(i);
    }
    false
}

fn dropped_sentence(source: &[String], old: &[String], new: &[String]) -> bool {
    if source.len() != old.len() || new.len() >= old.len() {
        return false;
    }
    let mut remaining = new.iter().peekable();
    let mut dropped = false;
    for (original, line) in source.iter().zip(old) {
        if remaining.next_if(|s| s.trim() == line.trim()).is_none()
            && original.split_whitespace().count() >= 3
            && line.split_whitespace().count() >= 3
            && !new.iter().any(|s| s.trim() == line.trim())
        {
            dropped = true;
        }
    }
    dropped && remaining.next().is_none()
}

impl Guard<'_> {
    pub fn regression(&self, source: &str, before: &str, after: &str) -> Option<&'static str> {
        if before == after || source.trim().is_empty() {
            return None;
        }
        let en = strip_marker_tokens(source);
        let old = strip_marker_tokens(before);
        let new = strip_marker_tokens(after);
        if !en.contains(|c: char| c.is_ascii_alphabetic()) {
            return None;
        }
        if new_loss(missing_numbers(&en, &old), missing_numbers(&en, &new)) {
            return Some("исчезло число или время из оригинала");
        }
        if cohesion::lost_term(&en, &old, &new, self.terms, self.morph) {
            return Some("потерян ранее сохранённый термин глоссария");
        }
        if let Some((count, n)) = motifs::refrain(&en, &old, self.morph)
            && n == count
            && motifs::refrain(&en, &new, self.morph).is_some_and(|(_, r)| r < count)
        {
            return Some("сокращён точный рефрен оригинала");
        }
        if parallel::lost(&en, &old, &new, self.morph) {
            return Some("утрачен подтверждённый повтор в параллельных фразах");
        }
        if !self.names.is_empty()
            && self.changed_speaker(&en, &new)
            && !self.changed_speaker(&en, &old)
        {
            return Some("появилось расхождение в атрибуции реплики");
        }
        let src = self.morph.split_sentences_en(&en);
        let lhs = self.morph.split_sentences_ru(&old);
        let rhs = self.morph.split_sentences_ru(&new);
        if dropped_sentence(&src, &lhs, &rhs) {
            return Some("при правке исчезло целое предложение");
        }
        if src.len() > 1 && src.len() == lhs.len() && lhs.len() == rhs.len() {
            return src
                .iter()
                .zip(lhs.iter().zip(&rhs))
                .filter(|(_, (a, b))| a != b)
                .find_map(|(s, (a, b))| self.meaning(s, a, b));
        }
        self.meaning(&en, &old, &new)
    }

    fn changed_speaker(&self, en: &str, ru: &str) -> bool {
        let turn = speakers::Turn {
            source: en,
            target: ru,
            narrator: None,
            section: "",
        };
        speakers::attribute(&[turn], self.names, &[], self.morph)
            .iter()
            .flat_map(|a| &a.findings)
            .any(|f| f.code == "SPEAKER-IDENTITY")
    }

    fn meaning(&self, en: &str, before: &str, after: &str) -> Option<&'static str> {
        let issues = |t: &str| {
            let mut codes = events::compare(en, t, self.names, self.morph)
                .into_iter()
                .map(|f| f.code)
                .collect::<Vec<_>>();
            codes.extend(
                check_semantic_drift_with_morph(en, t, self.morph)
                    .into_iter()
                    .filter(|f| matches!(f.code, "DRIFT-NEG-DROP" | "DRIFT-MODAL-OBLIG"))
                    .map(|f| f.code.to_owned()),
            );
            codes
        };
        let new = issues(after);
        if new.is_empty() {
            return None;
        }
        let old = issues(before);
        let code = new.iter().find(|code| !old.contains(code))?;
        Some(match code.as_str() {
            "EVENT-MODALITY" | "DRIFT-MODAL-OBLIG" => "изменение модальности требования",
            "EVENT-ROLES" => "изменились действующее лицо и объект действия",
            "EVENT-SIGN" => "изменился знак числа",
            "EVENT-QUANTIFIER" => "изменился объём отрицания",
            _ => "появилось расхождение в отрицании",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deletion_is_distinct_from_resegmentation() {
        let m = MorphEngine::bundled().unwrap();
        let g = Guard {
            morph: &m,
            terms: &[],
            names: &[],
        };
        let en = "It was cold. The door was open.";
        let old = "Было холодно. Дверь была открыта.";
        assert_eq!(
            g.regression(en, old, "Было холодно."),
            Some("при правке исчезло целое предложение")
        );
        assert_eq!(
            g.regression(en, old, "Было холодно, дверь была открыта."),
            None
        );
    }
    #[test]
    fn only_new_losses_block_an_edit() {
        let m = MorphEngine::bundled().unwrap();
        let names = [
            ("Mark".into(), "Марк".into()),
            ("Anna".into(), "Анна".into()),
        ];
        let terms = [("engine".into(), "двигатель".into())];
        let guard = Guard {
            morph: &m,
            terms: &terms,
            names: &names,
        };
        for (en, a, b) in [
            (
                "Mark rescued Anna.",
                "Марк спас Анну.",
                "Анна спасла Марка.",
            ),
            ("He must leave.", "Он должен уйти.", "Он может уйти."),
            (
                "He did not come. He did not write.",
                "Он пришёл. Он не писал.",
                "Он не пришёл. Он писал.",
            ),
            ("The engine stopped.", "Двигатель заглох.", "Мотор заглох."),
            (
                "He waited. He waited. He waited.",
                "Он ждал. Он ждал. Он ждал.",
                "Он долго ждал.",
            ),
            (
                "They found 17 ships.",
                "Нашли 17 кораблей.",
                "Нашли корабли.",
            ),
            (
                "“Stop,” Mark said.",
                "— Стой, — сказал Марк.",
                "— Стой, — сказала Анна.",
            ),
        ] {
            assert!(guard.regression(en, a, b).is_some(), "{en}");
        }
        assert!(
            guard
                .regression("He did not come.", "Он пришёл.", "Он не пришёл.")
                .is_none()
        );
        assert!(
            guard
                .regression("They found 17 ships.", "Нашли корабли.", "Корабли нашлись.")
                .is_none()
        );
        assert!(
            guard
                .regression(
                    "The engine stopped.",
                    "Двигатель заглох.",
                    "Заглох двигатель."
                )
                .is_none()
        );
        assert!(
            guard
                .regression("He came.", "Он пришёл.", "Он пришёл!")
                .is_none()
        );
        assert!(new_loss(vec!["1".into()], vec!["1".into(), "1".into()]));
    }
}
